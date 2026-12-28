//! Parser for the 802.11 information elements (IEs) of beacons.
//!
//! The bytes come from whatever is transmitting nearby, so nothing in them is
//! trusted: every read is bounds-checked and malformed elements are skipped.

use crate::channel::{Band, Span};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum Generation {
    #[default]
    Legacy,
    Wifi4,
    Wifi5,
    Wifi6,
    Wifi7,
}

impl Generation {
    pub fn label(self) -> &'static str {
        match self {
            Generation::Legacy => "legacy",
            Generation::Wifi4 => "WiFi 4",
            Generation::Wifi5 => "WiFi 5",
            Generation::Wifi6 => "WiFi 6",
            Generation::Wifi7 => "WiFi 7",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BssLoad {
    pub stations: u16,
    /// Share of time the AP sees the channel busy, 0-255.
    pub utilization: u8,
}

/// What an AP advertises, as far as WiSAK uses it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Info {
    pub primary: Option<u8>,
    pub generation: Generation,
    pub load: Option<BssLoad>,
    ht: Option<Ht>,
    vht: Option<Wide>,
    he6: Option<Wide>,
    eht: Option<Wide>,
    wpa: bool,
    /// Maker and model an access point states for WPS pairing.
    pub maker: Option<String>,
    pub model: Option<String>,
    rsn: Option<Vec<u8>>,
    /// The element list ended in the middle of an element.
    pub truncated: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Ht {
    /// +1 / -1: secondary channel above / below; 0: 20 MHz.
    secondary: i8,
    ccfs2: u8,
}

/// Width code and center channel numbers, as each operation element has them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Wide {
    width: u8,
    seg0: u8,
    seg1: u8,
}

fn wide(b: &[u8]) -> Option<Wide> {
    match b {
        [width, seg0, seg1, ..] => Some(Wide { width: *width, seg0: *seg0, seg1: *seg1 }),
        _ => None,
    }
}

pub fn parse(mut data: &[u8]) -> Info {
    let mut info = Info::default();
    while let [id, len, rest @ ..] = data {
        let Some((body, next)) = rest.split_at_checked(usize::from(*len)) else {
            info.truncated = true;
            break;
        };
        element(&mut info, *id, body);
        data = next;
    }
    info.truncated |= data.len() == 1;
    info
}

fn element(info: &mut Info, id: u8, body: &[u8]) {
    let mut at_least = |g| info.generation = info.generation.max(g);
    match (id, body) {
        // DSSS Parameter Set
        (3, [ch, ..]) => info.primary = Some(*ch),
        // BSS Load
        (11, [s0, s1, utilization, ..]) => {
            info.load = Some(BssLoad {
                stations: u16::from_le_bytes([*s0, *s1]),
                utilization: *utilization,
            });
        }
        (45, _) => at_least(Generation::Wifi4),
        (48, _) => info.rsn = Some(akms(body).unwrap_or_default()),
        // HT Operation
        (61, [ch, flags, p0, p1, ..]) => {
            info.primary = Some(*ch);
            let secondary = match (flags & 3, flags & 4 != 0) {
                (1, true) => 1,
                (3, true) => -1,
                _ => 0,
            };
            let ccfs2 = (u16::from_le_bytes([*p0, *p1]) >> 5) as u8;
            info.ht = Some(Ht { secondary, ccfs2 });
        }
        (191, _) => at_least(Generation::Wifi5),
        (192, _) => info.vht = wide(body),
        // Vendor: Microsoft WPA
        (221, [0x00, 0x50, 0xf2, 0x01, ..]) => info.wpa = true,
        // Vendor: WPS
        (221, [0x00, 0x50, 0xf2, 0x04, wps @ ..]) => {
            let (maker, model) = maker_and_model(wps);
            info.maker = maker.or(info.maker.take());
            info.model = model.or(info.model.take());
        }
        (255, [35, ..]) => at_least(Generation::Wifi6),
        (255, [36, he @ ..]) => {
            if let Some((primary, w)) = he_6ghz(he) {
                info.primary = Some(primary);
                info.he6 = Some(w);
            }
        }
        (255, [106, eht @ ..]) => info.eht = eht_operation(eht),
        (255, [108, ..]) => at_least(Generation::Wifi7),
        _ => {}
    }
}

/// WPS attributes: type (2), length (2), value.
fn maker_and_model(mut data: &[u8]) -> (Option<String>, Option<String>) {
    let (mut maker, mut name, mut number) = (None, None, None);
    while let [t0, t1, l0, l1, rest @ ..] = data {
        let len = usize::from(u16::from_be_bytes([*l0, *l1]));
        let Some((value, next)) = rest.split_at_checked(len) else { break };
        match u16::from_be_bytes([*t0, *t1]) {
            0x1021 => maker = label(value),
            0x1023 => name = label(value),
            0x1024 => number = label(value),
            _ => {}
        }
        data = next;
    }
    // Some makers put a phrase like "WPS Router" here and the model in the number.
    let vague = |s: &String| {
        let s = s.to_lowercase();
        s.contains("router") || s.contains("protected setup") || s.contains("access point")
    };
    let model = match name {
        Some(n) if vague(&n) => number.or(Some(n)),
        n => n.or(number),
    };
    (maker, model)
}

/// Short printable text; `None` when it says nothing, such as "123456".
fn label(raw: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(raw);
    let text: String = text.chars().filter(|c| !c.is_control()).take(40).collect();
    let text = text.trim();
    text.contains(char::is_alphabetic).then(|| text.to_string())
}

/// 6 GHz Operation Information inside HE Operation.
fn he_6ghz(b: &[u8]) -> Option<(u8, Wide)> {
    let params = u32::from_le_bytes([*b.first()?, *b.get(1)?, *b.get(2)?, 0]);
    if params & (1 << 17) == 0 {
        return None;
    }
    // Parameters (3), BSS color (1), basic MCS set (2), then optional fields.
    let mut at = 6;
    if params & (1 << 14) != 0 {
        at += 3; // VHT Operation Information
    }
    if params & (1 << 15) != 0 {
        at += 1; // Max Co-Hosted BSSID Indicator
    }
    let b = b.get(at..at + 5)?;
    Some((b[0], Wide { width: b[1] & 3, seg0: b[2], seg1: b[3] }))
}

/// EHT Operation Information; `None` when the AP leaves it out.
fn eht_operation(b: &[u8]) -> Option<Wide> {
    if b.first()? & 1 == 0 {
        return None;
    }
    // Parameters (1), basic MCS set (4).
    let mut w = wide(b.get(5..)?)?;
    w.width &= 7;
    Some(w)
}

/// AKM suite types of an RSN element (00-0F-AC suites only).
fn akms(b: &[u8]) -> Option<Vec<u8>> {
    let count = |at: usize| Some(usize::from(u16::from_le_bytes([*b.get(at)?, *b.get(at + 1)?])));
    // Version (2), group cipher (4), pairwise count (2) and list, AKM count (2) and list.
    let at = 8 + 4 * count(6)?;
    let list = b.get(at + 2..at + 2 + 4 * count(at)?)?;
    Some(
        list.as_chunks::<4>()
            .0
            .iter()
            .filter(|s| s[..3] == [0x00, 0x0f, 0xac])
            .map(|s| s[3])
            .collect(),
    )
}

impl Info {
    /// Occupied spectrum. `None` when the elements contradict the primary
    /// channel the BSS was heard on, so callers can fall back to 20 MHz.
    pub fn span(&self, band: Band, primary_mhz: u32) -> Option<Span> {
        let span = self.advertised(band, primary_mhz);
        span.holds(primary_mhz).then_some(span)
    }

    fn advertised(&self, band: Band, primary: u32) -> Span {
        let at = |ch: u8| band.mhz(ch);
        if let Some(w) = self.eht {
            return match w.width {
                0 => Span::new(at(w.seg0), 20),
                1 => Span::new(at(w.seg0), 40),
                2 => Span::new(at(w.seg0), 80),
                3 => Span::new(at(w.seg1), 160),
                _ => Span::new(at(w.seg1), 320),
            };
        }
        if band == Band::Ghz6 {
            return match self.he6 {
                Some(w) if w.width == 1 => Span::new(at(w.seg0), 40),
                Some(w) if w.width == 2 => Span::new(at(w.seg0), 80),
                Some(w) if w.width == 3 => two_segments(band, w.seg0, w.seg1),
                _ => Span::new(primary, 20),
            };
        }
        if band == Band::Ghz5 {
            match self.vht {
                Some(w) if w.width == 1 => {
                    // Newer APs put the second center in HT Operation instead.
                    let seg1 = if w.seg1 != 0 { w.seg1 } else { self.ht.map_or(0, |h| h.ccfs2) };
                    return two_segments(band, w.seg0, seg1);
                }
                Some(w) if w.width == 2 => return Span::new(at(w.seg0), 160),
                Some(w) if w.width == 3 => {
                    return Span { center: at(w.seg0), width: 80, second: Some(at(w.seg1)) };
                }
                _ => {}
            }
        }
        match self.ht.map_or(0, |h| h.secondary) {
            1 => Span::new(primary + 10, 40),
            -1 => Span::new(primary - 10, 40),
            _ => Span::new(primary, 20),
        }
    }

    /// Security shown to the user. `privacy` is the capability bit.
    pub fn security(&self, privacy: bool) -> &'static str {
        let Some(akms) = &self.rsn else {
            return match (self.wpa, privacy) {
                (true, _) => "WPA",
                (false, true) => "WEP",
                (false, false) => "Open",
            };
        };
        let has = |set: &[u8]| akms.iter().any(|a| set.contains(a));
        let sae = has(&[8, 9, 24, 25]);
        let psk = has(&[2, 4, 6]);
        match () {
            _ if sae && psk => "WPA2/WPA3",
            _ if sae => "WPA3",
            _ if psk && self.wpa => "WPA/WPA2",
            _ if psk => "WPA2",
            _ if has(&[18]) => "OWE",
            _ if has(&[1, 3, 5, 11, 12, 13, 22, 23]) => "Enterprise",
            _ => "RSN?",
        }
    }
}

/// 80 MHz block at `seg0`; `seg1` makes it 160 MHz (its center) or 80+80 MHz.
fn two_segments(band: Band, seg0: u8, seg1: u8) -> Span {
    if seg1 == 0 {
        Span::new(band.mhz(seg0), 80)
    } else if seg0.abs_diff(seg1) == 8 {
        Span::new(band.mhz(seg1), 160)
    } else {
        Span { center: band.mhz(seg0), width: 80, second: Some(band.mhz(seg1)) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ie(id: u8, body: &[u8]) -> Vec<u8> {
        [&[id, body.len() as u8], body].concat()
    }

    fn span(ies: &[Vec<u8>], band: Band, primary: u32) -> Option<Span> {
        parse(&ies.concat()).span(band, primary)
    }

    #[test]
    fn ht_widths() {
        let ht = |flags| ie(61, &[6, flags, 0, 0, 0]);
        assert_eq!(span(&[ht(0)], Band::Ghz2, 2437), Some(Span::new(2437, 20)));
        assert_eq!(span(&[ht(5)], Band::Ghz2, 2437), Some(Span::new(2447, 40)));
        assert_eq!(span(&[ht(7)], Band::Ghz2, 2437), Some(Span::new(2427, 40)));
    }

    #[test]
    fn vht_widths() {
        let ht = |ccfs2: u16| {
            let p = (ccfs2 << 5).to_le_bytes();
            ie(61, &[36, 5, p[0], p[1], 0])
        };
        let vht = |w, a, b| ie(192, &[w, a, b, 0, 0]);
        let go = |ies: &[Vec<u8>]| span(ies, Band::Ghz5, 5180);
        assert_eq!(go(&[ht(0), vht(0, 0, 0)]), Some(Span::new(5190, 40)));
        assert_eq!(go(&[ht(0), vht(1, 42, 0)]), Some(Span::new(5210, 80)));
        assert_eq!(go(&[ht(0), vht(1, 42, 50)]), Some(Span::new(5250, 160)));
        assert_eq!(go(&[ht(50), vht(1, 42, 0)]), Some(Span::new(5250, 160)));
        let split = Span { center: 5210, width: 80, second: Some(5775) };
        assert_eq!(go(&[ht(0), vht(1, 42, 155)]), Some(split));
    }

    #[test]
    fn he_and_eht_6ghz() {
        // HE params with only the 6 GHz bit set; primary channel 37.
        let he = |w, a, b| ie(255, &[36, 0, 0, 2, 0, 0, 0, 37, w, a, b, 0]);
        let go = |ies: &[Vec<u8>]| span(ies, Band::Ghz6, 6135);
        assert_eq!(go(&[he(0, 37, 0)]), Some(Span::new(6135, 20)));
        assert_eq!(go(&[he(2, 39, 0)]), Some(Span::new(6145, 80)));
        assert_eq!(go(&[he(3, 39, 47)]), Some(Span::new(6185, 160)));
        let eht = ie(255, &[106, 1, 0, 0, 0, 0, 4, 47, 31]);
        assert_eq!(go(&[he(3, 39, 47), eht]), Some(Span::new(6105, 320)));
        assert_eq!(parse(&he(3, 39, 47)).primary, Some(37));
    }

    #[test]
    fn he_optional_fields_shift_the_6ghz_info() {
        // Bits 14, 15 and 17: three VHT bytes and one co-hosted byte come first.
        let he = ie(255, &[36, 0, 0xc0, 2, 0, 0, 0, 9, 9, 9, 9, 37, 2, 39, 0, 0]);
        assert_eq!(span(&[he], Band::Ghz6, 6135), Some(Span::new(6145, 80)));
    }

    #[test]
    fn contradicting_span_is_rejected() {
        let ies = [ie(61, &[36, 5, 0, 0, 0]), ie(192, &[1, 155, 0, 0, 0])];
        assert_eq!(span(&ies, Band::Ghz5, 5180), None);
    }

    #[test]
    fn security() {
        let rsn = |akms: &[u8]| {
            let mut b = vec![1, 0, 0, 0x0f, 0xac, 4, 1, 0, 0, 0x0f, 0xac, 4, akms.len() as u8, 0];
            akms.iter().for_each(|a| b.extend([0, 0x0f, 0xac, *a]));
            parse(&ie(48, &b))
        };
        assert_eq!(rsn(&[2]).security(true), "WPA2");
        assert_eq!(rsn(&[2, 8]).security(true), "WPA2/WPA3");
        assert_eq!(rsn(&[8]).security(true), "WPA3");
        assert_eq!(rsn(&[1]).security(true), "Enterprise");
        assert_eq!(parse(&[]).security(true), "WEP");
        assert_eq!(parse(&[]).security(false), "Open");
        // Counts that run past the element must not panic.
        assert_eq!(parse(&ie(48, &[1, 0, 0, 15, 172, 4, 255, 255])).security(true), "RSN?");
    }

    #[test]
    fn load_and_generation() {
        let info = parse(&[ie(11, &[3, 0, 128, 0, 0]), ie(45, &[]), ie(255, &[108])].concat());
        assert_eq!(info.load, Some(BssLoad { stations: 3, utilization: 128 }));
        assert_eq!(info.generation, Generation::Wifi7);
    }

    #[test]
    fn wps_maker_and_model() {
        let attribute =
            |id: u8, text: &str| [&[0x10, id, 0, text.len() as u8], text.as_bytes()].concat();
        let wps = |list: &[(u8, &str)]| {
            let list = list.iter().flat_map(|(id, text)| attribute(*id, text));
            let body: Vec<u8> = [0x00, 0x50, 0xf2, 0x04].into_iter().chain(list).collect();
            let info = parse(&ie(221, &body));
            (info.maker, info.model)
        };
        let some = |s: &str| Some(s.to_string());
        assert_eq!(
            wps(&[(0x21, "Example\0"), (0x23, "EX-1"), (0x24, "123")]),
            (some("Example"), some("EX-1"))
        );
        assert_eq!(wps(&[(0x23, "WPS Router"), (0x24, "EX-2")]), (None, some("EX-2")));
        assert_eq!(wps(&[(0x21, " "), (0x23, "123456")]), (None, None));
        // A length past the end.
        assert_eq!(parse(&ie(221, &[0, 0x50, 0xf2, 4, 0x10, 0x21, 9, 9, 65])).maker, None);
    }

    #[test]
    fn hostile_input_never_panics() {
        assert!(parse(&[61, 200, 1, 2]).truncated);
        // Deterministic pseudo-random bytes, weighted towards the parsed IDs.
        let ids = [3, 11, 48, 61, 191, 192, 221, 255, 255, 255];
        let exts = [35, 36, 106, 108];
        let mut x = 0x9e37_79b9_u32;
        let mut next = || {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x
        };
        for _ in 0..200_000 {
            let mut data = Vec::new();
            for _ in 0..4 {
                let id = ids[next() as usize % ids.len()];
                let mut body: Vec<u8> = (0..next() % 24).map(|_| next() as u8).collect();
                if id == 255 && !body.is_empty() {
                    body[0] = exts[next() as usize % exts.len()];
                }
                if id == 221 {
                    body.splice(..0, [0, 0x50, 0xf2, 4, 0x10, 0x21, 0]);
                }
                data.extend(ie(id, &body));
            }
            data.truncate(data.len() - next() as usize % 3 % (data.len() + 1));
            let info = parse(&data);
            for (band, mhz) in [(Band::Ghz2, 2412), (Band::Ghz5, 5180), (Band::Ghz6, 5955)] {
                info.span(band, mhz);
            }
            info.security(true);
        }
    }
}
