//! Channel graph: frequency across, signal strength up, one shape per network.

use eframe::egui::{
    self, Align2, Color32, FontId, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Ui, pos2, vec2,
};
use rust_i18n::t;
use wisak::channel::{Band, Span};
use wisak::model::Network;

use crate::theme::{AMBER, CARD, CARD_BORDER, GREEN, MUTED, TEXT};

const FLOOR: f32 = -95.0;
const TOP: f32 = -20.0;
/// Pixels between the two parts of the 5 GHz band.
const GAP: f32 = 14.0;

pub struct Item<'a> {
    pub network: &'a Network,
    pub color: Color32,
    pub name: String,
    /// Maker, model and relation to other networks; may be empty.
    pub device: String,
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

/// Channels labelled on the axis; `true` for the ones to read first.
fn ticks(band: Band) -> Vec<(u8, bool)> {
    match band {
        Band::Ghz2 => (1..=14).map(|c| (c, matches!(c, 1 | 6 | 11))).collect(),
        Band::Ghz5 => (36..=64)
            .step_by(4)
            .chain((100..=144).step_by(4))
            .chain((149..=177).step_by(4))
            .map(|c| (c, true))
            .collect(),
        Band::Ghz6 => (1..=233).step_by(4).map(|c| (c, c % 16 == 5)).collect(),
    }
}

struct Axis {
    plot: Rect,
    /// (low MHz, high MHz, left x, pixels per MHz)
    parts: Vec<(f32, f32, f32, f32)>,
}

impl Axis {
    fn new(plot: Rect, segments: &[(f32, f32)]) -> Axis {
        let total: f32 = segments.iter().map(|(a, b)| b - a).sum();
        let scale = (plot.width() - GAP * (segments.len() - 1) as f32) / total;
        let mut left = plot.left();
        let mut parts = Vec::new();
        for (a, b) in segments {
            parts.push((*a, *b, left, scale));
            left += (b - a) * scale + GAP;
        }
        Axis { plot, parts }
    }

    fn x(&self, mhz: f32) -> Option<f32> {
        let part = self.parts.iter().find(|p| (p.0..=p.1).contains(&mhz))?;
        Some(part.2 + (mhz - part.0) * part.3)
    }

    fn y(&self, dbm: f32) -> f32 {
        let t = (dbm.clamp(FLOOR, TOP) - FLOOR) / (TOP - FLOOR);
        self.plot.bottom() - t * self.plot.height()
    }
}

/// Draws the graph. Returns the network clicked, or `Some(None)` for a click
/// on empty space.
pub fn show(
    ui: &mut Ui,
    height: f32,
    band: Band,
    items: &[Item],
    selected: Option<[u8; 6]>,
    suggested: Option<Span>,
) -> Option<Option<[u8; 6]>> {
    let (outer, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
    let plot = Rect::from_min_max(outer.min + vec2(44.0, 10.0), outer.max - vec2(12.0, 44.0));
    let axis = Axis::new(plot, &segments(band, items));
    let painter = ui.painter_at(outer);
    let small = FontId::proportional(11.0);

    // Where the advice points, behind everything else.
    if let Some(s) = suggested
        && let (Some(a), Some(b)) = (axis.x(s.low() as f32), axis.x(s.high() as f32))
    {
        let area = Rect::from_min_max(pos2(a, plot.top()), pos2(b, plot.bottom()));
        painter.rect_filled(area, 4.0, GREEN.gamma_multiply(0.10));
        let at = pos2((a + b) / 2.0, plot.top() + 2.0);
        painter.text(at, Align2::CENTER_TOP, t!("chart.suggested"), small.clone(), GREEN);
    }

    for dbm in (-90..=-30).step_by(10) {
        let y = axis.y(dbm as f32);
        for p in &axis.parts {
            let x = p.2..=p.2 + (p.1 - p.0) * p.3;
            painter.hline(x, y, Stroke::new(1.0, CARD_BORDER.gamma_multiply(0.7)));
        }
        let at = pos2(plot.left() - 6.0, y);
        painter.text(at, Align2::RIGHT_CENTER, dbm.to_string(), small.clone(), MUTED);
    }
    painter.text(outer.min + vec2(0.0, 2.0), Align2::LEFT_TOP, "dBm", small.clone(), MUTED);
    if items.iter().any(|i| i.network.span.width > 20) {
        let at = pos2(plot.right(), outer.top() + 2.0);
        painter.text(at, Align2::RIGHT_TOP, t!("chart.legend"), small.clone(), MUTED);
    }

    let mut last = f32::MIN;
    for (channel, strong) in ticks(band) {
        let Some(x) = axis.x(band.mhz(channel) as f32) else {
            continue;
        };
        painter.vline(x, plot.bottom()..=plot.bottom() + 4.0, Stroke::new(1.0, MUTED));
        if x - last < 19.0 {
            continue;
        }
        last = x;
        let color = if strong { TEXT } else { MUTED };
        let at = pos2(x, plot.bottom() + 6.0);
        painter.text(
            at,
            Align2::CENTER_TOP,
            channel.to_string(),
            FontId::proportional(12.0),
            color,
        );
    }
    // Channels shared with radar, where an AP may have to leave suddenly.
    if band == Band::Ghz5 {
        for (a, b) in [(5250.0, 5330.0), (5490.0, 5730.0)] {
            let (Some(a), Some(b)) = (axis.x(a), axis.x(b)) else {
                continue;
            };
            let y = plot.bottom() + 24.0;
            painter.hline(a..=b, y, Stroke::new(2.0, AMBER.gamma_multiply(0.6)));
            let at = pos2((a + b) / 2.0, y + 3.0);
            painter.text(at, Align2::CENTER_TOP, t!("chart.dfs"), small.clone(), AMBER);
        }
    }

    // Strong networks first, so weaker ones stay visible; the selection on top.
    let mut order: Vec<&Item> = items.iter().collect();
    order.sort_by_key(|i| (selected == Some(i.network.bssid), -i.network.rssi));
    let mut labels: Vec<Rect> = Vec::new();
    let mut tops: Vec<(Rect, &Item)> = Vec::new();
    for item in &order {
        let n = item.network;
        let is_selected = selected == Some(n.bssid);
        let mut strength = if selected.is_some() && !is_selected { 0.35 } else { 1.0 };
        if n.missed > 0 {
            strength *= 0.5;
        }
        let color = item.color.gamma_multiply(strength);
        let y = axis.y(n.rssi as f32);
        for (low, high) in n.span.blocks() {
            let (Some(a), Some(b)) = (axis.x(low as f32), axis.x(high as f32)) else {
                continue;
            };
            let slope = ((b - a) * 0.06).clamp(2.0, 8.0);
            let shape = [
                pos2(a, plot.bottom()),
                pos2(a + slope, y),
                pos2(b - slope, y),
                pos2(b, plot.bottom()),
            ];
            // The primary channel is always in use; the rest only while the
            // access point sends at full width, so it is drawn fainter.
            let fill = |alpha: f32| item.color.gamma_multiply(alpha * strength);
            let extension = fill(if is_selected { 0.22 } else { 0.09 });
            painter.add(Shape::convex_polygon(shape.to_vec(), extension, Stroke::NONE));
            if (low..high).contains(&n.primary) {
                let edges = [n.primary as f32 - 10.0, n.primary as f32 + 10.0].map(|f| axis.x(f));
                if let [Some(from), Some(to)] = edges {
                    // Follow the slanted sides when the primary is at an edge.
                    let (left, right) = (from.max(a + slope), to.min(b - slope));
                    let primary = vec![
                        pos2(from, plot.bottom()),
                        pos2(left, y),
                        pos2(right, y),
                        pos2(to, plot.bottom()),
                    ];
                    let color = fill(if is_selected { 0.35 } else { 0.2 });
                    painter.add(Shape::convex_polygon(primary, color, Stroke::NONE));
                }
            }
            let width = if is_selected || n.connected { 2.5 } else { 1.5 };
            painter.add(Shape::line(shape.to_vec(), Stroke::new(width, color)));
            tops.push((Rect::from_min_max(pos2(a, y), pos2(b, plot.bottom())), item));
        }
        // A dot marks the primary channel inside a wide one.
        if let Some(x) = axis.x(n.primary as f32) {
            painter.circle_filled(pos2(x, y), 3.5, color);
        }
        label(&painter, &axis, item, color, &mut labels);
    }

    let hovered = response.hover_pos().and_then(|p| pick(&tops, p));
    let clicked = response.clicked().then(|| hovered.map(|i| i.network.bssid));
    if let Some(item) = hovered {
        response.on_hover_ui_at_pointer(|ui| tooltip(ui, item));
    }
    clicked
}

/// Name above the shape, moved up while it would cover another name.
fn label(
    painter: &egui::Painter,
    axis: &Axis,
    item: &Item,
    color: Color32,
    placed: &mut Vec<Rect>,
) {
    let span = item.network.span;
    let Some(x) = axis.x(span.center as f32) else {
        return;
    };
    let galley = painter.layout_no_wrap(item.name.clone(), FontId::proportional(12.0), color);
    let size = galley.size();
    let plot = axis.plot;
    let left = (x - size.x / 2.0).clamp(plot.left(), (plot.right() - size.x).max(plot.left()));
    let mut rect =
        Rect::from_min_size(pos2(left, axis.y(item.network.rssi as f32) - size.y - 4.0), size);
    while let Some(other) = placed.iter().find(|r| r.expand(1.0).intersects(rect)) {
        rect = rect.translate(vec2(0.0, other.top() - rect.bottom() - 2.0));
    }
    // No room left above: the name is still in the tooltip and the table.
    if rect.top() < plot.top() - 8.0 {
        return;
    }
    painter.rect_filled(rect.expand2(vec2(3.0, 0.0)), 3.0, CARD.gamma_multiply(0.75));
    painter.galley(rect.min, galley, color);
    placed.push(rect);
}

/// The network whose top edge is the closest one above the pointer.
fn pick<'a>(tops: &[(Rect, &'a Item<'a>)], p: Pos2) -> Option<&'a Item<'a>> {
    tops.iter()
        .filter(|(r, _)| r.expand(3.0).contains(p))
        .max_by(|a, b| a.0.top().total_cmp(&b.0.top()))
        .map(|(_, i)| *i)
}

fn tooltip(ui: &mut Ui, item: &Item) {
    let n = item.network;
    ui.label(egui::RichText::new(&item.name).strong().color(item.color));
    let channel = n.channel.map_or("?".into(), |c| c.to_string());
    ui.label(t!("chart.tip_channel", channel = channel, width = n.width_label()));
    if n.span.width > 20 {
        ui.colored_label(MUTED, t!("chart.tip_extended", width = n.span.width - 20));
    }
    ui.label(format!("{}–{} MHz", n.span.low(), n.span.high()));
    ui.label(format!("{} dBm · {} · {}", n.rssi, n.generation_label(), n.security));
    if !item.device.is_empty() {
        ui.label(&item.device);
    }
    if n.missed > 0 {
        ui.colored_label(MUTED, t!("chart.tip_missed"));
    }
}

/// Bars of the movement experiment. The line marks 1, where movement starts.
pub fn activity(ui: &mut Ui, history: impl ExactSizeIterator<Item = f32>) {
    let (rect, _) = ui.allocate_exact_size(vec2(240.0, 28.0), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 4.0, CARD_BORDER.gamma_multiply(0.5));
    let step = rect.width() / 120.0;
    let mut x = rect.right() - step * history.len() as f32;
    for level in history {
        let height = (level / 2.0).clamp(0.03, 1.0) * rect.height();
        let bar = Rect::from_min_max(
            pos2(x, rect.bottom() - height),
            pos2(x + step * 0.7, rect.bottom()),
        );
        painter.rect_filled(bar, 0.0, if level > 1.0 { AMBER } else { GREEN });
        x += step;
    }
    let line = Stroke::new(1.0, MUTED.gamma_multiply(0.6));
    painter.hline(rect.x_range(), rect.center().y, line);
}

/// Small square showing a network's color in the table.
pub fn swatch(ui: &mut Ui, color: Color32, connected: bool) {
    let (rect, _) = ui.allocate_exact_size(vec2(12.0, 12.0), Sense::hover());
    ui.painter().rect_filled(rect, 3.0, color);
    if connected {
        ui.painter().rect_stroke(
            rect.expand(2.0),
            4.0,
            Stroke::new(1.5, TEXT),
            StrokeKind::Outside,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn axis_cuts_the_gap_in_5_ghz() {
        let plot = Rect::from_min_size(pos2(0.0, 0.0), vec2(1000.0, 100.0));
        let axis = Axis::new(plot, &segments(Band::Ghz5, &[]));
        assert_eq!(axis.x(5165.0), Some(0.0));
        assert!((axis.x(5900.0).unwrap() - 1000.0).abs() < 0.1);
        assert_eq!(axis.x(5400.0), None);
        assert_eq!((axis.y(FLOOR), axis.y(TOP)), (100.0, 0.0));
        assert_eq!(axis.y(-200.0), 100.0);
    }

    #[test]
    fn every_channel_block_fits_its_segment() {
        for (low, high) in [(5170.0, 5330.0), (5490.0, 5730.0), (5735.0, 5895.0)] {
            let plot = Rect::from_min_size(pos2(0.0, 0.0), vec2(1000.0, 100.0));
            let axis = Axis::new(plot, &segments(Band::Ghz5, &[]));
            assert!(axis.x(low).is_some() && axis.x(high).is_some());
        }
    }
}
