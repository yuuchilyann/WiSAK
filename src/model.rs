//! Scan results as WiSAK shows them, and how they carry over between scans.

use crate::channel::{Band, Span};
use crate::ie::{self, BssLoad, Generation};
use crate::scan::Bss;
use crate::vendor;

/// Scans a network may be missing from before it is dropped. A single scan
/// often misses some access points.
const KEEP_MISSED: u8 = 3;

#[derive(Debug, Clone)]
pub struct Network {
    /// Printable name; empty when hidden.
    pub ssid: String,
    pub bssid: [u8; 6],
    pub rssi: i32,
    /// Signal averaged over recent scans, for decisions that should not jump.
    pub level: f32,
    pub band: Band,
    pub channel: Option<u8>,
    pub primary: u32,
    pub span: Span,
    /// The beacon contradicts the frequency it was heard on.
    pub odd: bool,
    pub generation: Generation,
    pub load: Option<BssLoad>,
    pub security: &'static str,
    /// From the beacon if it says so, otherwise from the address.
    pub maker: Option<String>,
    pub model: Option<String>,
    pub connected: bool,
    /// Scans in a row that did not see it.
    pub missed: u8,
}

impl Network {
    /// `None` for frequencies outside the WiFi bands WiSAK knows.
    pub fn new(b: &Bss) -> Option<Network> {
        let primary = b.primary_khz / 1000;
        let band = Band::of(primary)?;
        let channel = band.channel(primary);
        let info = ie::parse(&b.ies);
        let summary = b.summary.filter(|_| b.ies.is_empty());
        let span = match summary {
            Some(s) => Span::block(band, primary, s.width),
            None => info.span(band, primary),
        };
        Some(Network {
            ssid: printable(&b.ssid),
            bssid: b.bssid,
            rssi: b.rssi_dbm,
            level: b.rssi_dbm as f32,
            band,
            channel,
            primary,
            span: span.unwrap_or(Span::new(primary, 20)),
            odd: span.is_none() || (info.primary.is_some() && info.primary != channel),
            generation: summary.map_or(info.generation, |s| s.generation),
            load: info.load,
            security: summary.map_or_else(|| info.security(b.privacy), |s| s.security),
            maker: info.maker.or_else(|| vendor::lookup(b.bssid).map(String::from)),
            model: info.model,
            connected: b.connected,
            missed: 0,
        })
    }

    pub fn width_label(&self) -> String {
        match self.span.second {
            Some(_) => "80+80".into(),
            None => self.span.width.to_string(),
        }
    }

    pub fn generation_label(&self) -> &'static str {
        match (self.generation, self.band) {
            (Generation::Wifi6, Band::Ghz6) => "WiFi 6E",
            (g, _) => g.label(),
        }
    }

    /// Channel busy time the AP reports, in percent.
    pub fn busy(&self) -> Option<u32> {
        self.load.map(|l| u32::from(l.utilization) * 100 / 255)
    }

    pub fn bssid_label(&self, mask: bool) -> String {
        let b = self.bssid;
        if mask {
            return format!("{:02x}:{:02x}:{:02x}:xx:xx:xx", b[0], b[1], b[2]);
        }
        b.map(|x| format!("{x:02x}")).join(":")
    }
}

/// SSIDs are arbitrary bytes: replace control characters. All-zero is hidden.
fn printable(raw: &[u8]) -> String {
    if raw.iter().all(|b| *b == 0) {
        return String::new();
    }
    let clean = |c: char| if c.is_control() { '\u{fffd}' } else { c };
    String::from_utf8_lossy(raw).chars().map(clean).collect()
}

/// Merge a new scan into the known networks.
pub fn merge(known: &mut Vec<Network>, scan: &[Bss]) {
    let new: Vec<Network> = scan.iter().filter_map(Network::new).collect();
    for n in known.iter_mut() {
        n.missed = n.missed.saturating_add(1);
        n.connected = false;
    }
    for n in new {
        match known.iter_mut().find(|k| k.bssid == n.bssid && k.band == n.band) {
            Some(k) => {
                let level = 0.7 * k.level + 0.3 * n.level;
                *k = Network { level, ..n };
            }
            None => known.push(n),
        }
    }
    known.retain(|n| n.missed < KEEP_MISSED);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan::Summary;

    fn bss(id: u8, mhz: u32) -> Bss {
        Bss {
            ssid: b"test".to_vec(),
            bssid: [2, 0, 0, 0, 0, id],
            rssi_dbm: -50,
            primary_khz: mhz * 1000,
            privacy: true,
            ies: Vec::new(),
            summary: None,
            connected: id == 1,
        }
    }

    #[test]
    fn missing_networks_stay_for_a_few_scans() {
        let mut list = Vec::new();
        merge(&mut list, &[bss(1, 2412), bss(2, 2437)]);
        assert!(list[0].connected);
        merge(&mut list, &[bss(2, 2462)]);
        assert_eq!((list.len(), list[0].missed, list[0].connected), (2, 1, false));
        assert_eq!((list[1].channel, list[1].missed), (Some(11), 0));
        merge(&mut list, &[bss(2, 2462)]);
        merge(&mut list, &[bss(2, 2462)]);
        assert_eq!(list.len(), 1);
    }

    #[test]
    fn a_summary_replaces_missing_elements() {
        let summary = Summary { width: 80, generation: Generation::Wifi6, security: "WPA3" };
        let mut b = Bss { summary: Some(summary), ..bss(2, 5200) };
        let n = Network::new(&b).unwrap();
        assert_eq!((n.span, n.odd), (Span::new(5210, 80), false));
        assert_eq!((n.generation, n.security), (Generation::Wifi6, "WPA3"));
        // The elements themselves say more, so they win.
        b.ies = vec![45, 0];
        let n = Network::new(&b).unwrap();
        assert_eq!((n.span.width, n.generation), (20, Generation::Wifi4));
    }

    #[test]
    fn names_are_safe_to_show() {
        assert_eq!(printable(&[0, 0]), "");
        assert_eq!(printable(b"a\x1b[2Jb"), "a\u{fffd}[2Jb");
    }
}
