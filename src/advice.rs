//! Which networks come from one access point, how crowded each channel is, and
//! which channel to move to.
//!
//! The score is a model, not a measurement: it adds up what a scan can hear.
//! It knows nothing about interference that is not WiFi.

use crate::channel::{Band, Span};
use crate::model::Network;

/// Moving must gain at least this much, so advice does not flip with noise.
const WORTH_MOVING: f32 = 0.35;
/// Small handicap for channels an access point may have to leave for radar.
const DFS_HANDICAP: f32 = 0.15;

/// Group number per network; networks of one radio share a number.
///
/// Access points derive the BSSIDs of extra SSIDs from one base address by
/// changing the first byte or the end of the last one. Vendors differ, so this
/// can miss a pair, but it does not join different brands.
pub fn groups(list: &[Network]) -> Vec<usize> {
    let mut group: Vec<usize> = (0..list.len()).collect();
    for i in 0..list.len() {
        for j in 0..i {
            if same_radio(&list[i], &list[j]) && group[i] != group[j] {
                let (from, to) = (group[i].max(group[j]), group[i].min(group[j]));
                group.iter_mut().filter(|g| **g == from).for_each(|g| *g = to);
            }
        }
    }
    group
}

fn same_radio(a: &Network, b: &Network) -> bool {
    a.band == b.band
        && a.primary == b.primary
        && close(a.bssid, b.bssid)
        && (a.level - b.level).abs() <= 15.0
}

/// The strongest named network that seems to come from the same access point as
/// `list[i]`: on the same radio, otherwise on another band. A guess from
/// neighboring addresses.
pub fn kin(list: &[Network], groups: &[usize], i: usize) -> Option<usize> {
    let strongest = |same: &dyn Fn(usize) -> bool| {
        let named = (0..list.len()).filter(|j| *j != i && !list[*j].ssid.is_empty() && same(*j));
        named.max_by(|a, b| list[*a].level.total_cmp(&list[*b].level))
    };
    strongest(&|j| groups[j] == groups[i]).or_else(|| {
        strongest(&|j| list[j].band != list[i].band && close(list[i].bssid, list[j].bssid))
    })
}

fn close(a: [u8; 6], b: [u8; 6]) -> bool {
    a[1..5] == b[1..5] && a[5].abs_diff(b[5]) < 16
}

/// How many other access points share spectrum with `list[i]`.
pub fn overlaps(list: &[Network], groups: &[usize], i: usize) -> usize {
    let mut found: Vec<usize> = (0..list.len())
        .filter(|j| groups[*j] != groups[i])
        .filter(|j| list[*j].band == list[i].band && list[*j].span.overlaps(list[i].span))
        .map(|j| groups[j])
        .collect();
    found.sort_unstable();
    found.dedup();
    found.len()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Crowding {
    Free,
    Low,
    Medium,
    High,
}

/// How a block of spectrum looks for one access point.
#[derive(Debug, Clone, PartialEq)]
pub struct Rating {
    /// Primary ("control") channel to set.
    pub channel: u8,
    /// First and last 20 MHz channel of the block.
    pub first: u8,
    pub last: u8,
    pub span: Span,
    pub score: f32,
    pub dfs: bool,
    /// Other access points using some of it.
    pub neighbors: usize,
    /// Index of the strongest of them.
    pub strongest: Option<usize>,
}

impl Rating {
    pub fn crowding(&self) -> Crowding {
        match self.score {
            _ if self.neighbors == 0 => Crowding::Free,
            s if s < 0.6 => Crowding::Low,
            s if s < 1.5 => Crowding::Medium,
            _ => Crowding::High,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Advice {
    /// The channel in use, when the advice is for one network.
    pub current: Option<Rating>,
    /// Candidates, best first.
    pub ranking: Vec<Rating>,
    pub width: u32,
}

impl Advice {
    /// The best candidate, if moving there is worth it.
    pub fn better(&self) -> Option<&Rating> {
        let best = self.ranking.first()?;
        match &self.current {
            Some(now) => (best.cost() + WORTH_MOVING < now.cost()).then_some(best),
            None => Some(best),
        }
    }
}

impl Rating {
    fn cost(&self) -> f32 {
        self.score + if self.dfs { DFS_HANDICAP } else { 0.0 }
    }
}

/// Advice for the access point of `target`, or for the band as a whole.
pub fn advise(list: &[Network], groups: &[usize], band: Band, target: Option<usize>) -> Advice {
    let target = target.filter(|i| list[*i].band == band);
    let own = target.map(|i| groups[i]);
    let width = match (band, target.map(|i| list[i].span.width)) {
        (Band::Ghz2, _) => 20,
        (_, Some(w)) => w.min(160),
        (_, None) => 80,
    };
    let rate = |primary: u8, span: Span| rate(list, groups, band, own, primary, span);
    // When a block has to be shared, use the primary channel of its strongest
    // user, so that both hear each other and take turns.
    let aligned = |(channel, span): (u8, Span)| {
        let plain = rate(channel, span);
        let same = plain
            .strongest
            .map(|i| &list[i])
            .filter(|n| span.holds(n.primary))
            .and_then(|n| Some(rate(n.channel?, span)));
        same.filter(|s| s.score < plain.score).unwrap_or(plain)
    };
    let mut ranking: Vec<Rating> = candidates(band, width).map(aligned).collect();
    ranking.sort_by(|a, b| a.cost().total_cmp(&b.cost()).then(a.channel.cmp(&b.channel)));
    let current = target.and_then(|i| Some(rate(list[i].channel?, list[i].span)));
    Advice { current, ranking, width }
}

/// Channels worth setting on a router: first channel and block.
fn candidates(band: Band, width: u32) -> impl Iterator<Item = (u8, Span)> {
    // (first channel, last channel) of the runs that blocks are cut from.
    let (runs, step): (&[(u8, u8)], u8) = match band {
        // The only three that do not overlap each other.
        Band::Ghz2 => (&[(1, 1), (6, 6), (11, 11)], 4),
        // Without 120-128 (5600-5650 MHz, weather radar), often not allowed.
        Band::Ghz5 => (&[(36, 64), (100, 116), (132, 144), (149, 165)], 4),
        // 5945-6425 MHz, the part open in Taiwan and Europe.
        Band::Ghz6 => (&[(1, 93)], 4),
    };
    let block = (width / 20) as u8 * step;
    runs.iter().flat_map(move |(first, last)| {
        (*first..=*last)
            .step_by(usize::from(block))
            .filter(move |c| c + (block - step) <= *last)
            .map(move |c| (c, Span::new(band.mhz(c) + width / 2 - 10, width)))
    })
}

fn rate(
    list: &[Network],
    groups: &[usize],
    band: Band,
    own: Option<usize>,
    channel: u8,
    span: Span,
) -> Rating {
    // The strongest signal of each other access point stands for all of it.
    let mut others: Vec<usize> = Vec::new();
    for (i, n) in list.iter().enumerate() {
        if n.band != band || Some(groups[i]) == own || !n.span.overlaps(span) {
            continue;
        }
        match others.iter_mut().find(|j| groups[**j] == groups[i]) {
            Some(j) if n.level > list[*j].level => *j = i,
            Some(_) => {}
            None => others.push(i),
        }
    }
    let score = others.iter().map(|i| burden(&list[*i], band, band.mhz(channel), span)).sum();
    let first = band.channel(span.low() + 10).unwrap_or(channel);
    let last = span.high().checked_sub(10).and_then(|mhz| band.channel(mhz)).unwrap_or(channel);
    let dfs = band == Band::Ghz5 && span.blocks().any(|(low, high)| low < 5730 && high > 5250);
    Rating {
        channel,
        first,
        last,
        span,
        score,
        dfs,
        neighbors: others.len(),
        strongest: others.into_iter().max_by(|a, b| list[*a].level.total_cmp(&list[*b].level)),
    }
}

/// What one neighbor costs: about 1 for a strong one on the same channel.
fn burden(n: &Network, band: Band, primary: u32, span: Span) -> f32 {
    // Even a weak neighbor takes air time, so this falls slowly with distance:
    // -45 dBm and above counts fully, -95 dBm not at all.
    let strength = ((n.level + 95.0) / 50.0).clamp(0.0, 1.0);
    let covered = shared(n.span, span) as f32 / total(span) as f32;
    // With the same primary channel access points take turns. In 2.4 GHz others
    // overlap partly and are only noise to each other. In 5 and 6 GHz a neighbor
    // on the extension channels is detected far less reliably (-72 instead of
    // about -82 dBm), so it collides more.
    let noise = match band {
        _ if n.primary == primary => 1.0,
        Band::Ghz2 => 1.3,
        _ => 1.15,
    };
    // Air time in use, when the access point reports it. Unknown counts as average.
    let busy = n.busy().map_or(1.0, |b| 0.7 + b as f32 / 100.0);
    strength * (0.4 + 0.6 * covered) * noise * busy
}

fn total(s: Span) -> u32 {
    s.blocks().map(|(a, b)| b - a).sum::<u32>().max(1)
}

fn shared(a: Span, b: Span) -> u32 {
    let one = |(a0, a1): (u32, u32), (b0, b1): (u32, u32)| a1.min(b1).saturating_sub(a0.max(b0));
    a.blocks().flat_map(|x| b.blocks().map(move |y| one(x, y))).sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model;
    use crate::scan::Bss;

    fn ie(id: u8, body: &[u8]) -> Vec<u8> {
        [&[id, body.len() as u8], body].concat()
    }

    /// (BSSID bytes 0, 4 and 5; MHz; dBm; 80 MHz center channel or 0)
    fn networks(list: &[([u8; 3], u32, i32, u8)]) -> Vec<Network> {
        let scan: Vec<Bss> = list
            .iter()
            .map(|(id, mhz, rssi, seg0)| Bss {
                ssid: b"x".to_vec(),
                bssid: [id[0], 0, 0, 0, id[1], id[2]],
                rssi_dbm: *rssi,
                primary_khz: mhz * 1000,
                privacy: true,
                ies: if *seg0 == 0 { vec![] } else { ie(192, &[1, *seg0, 0, 0, 0]) },
                summary: None,
                connected: false,
            })
            .collect();
        let mut out = Vec::new();
        model::merge(&mut out, &scan);
        out
    }

    fn channels(a: &Advice) -> Vec<u8> {
        a.ranking.iter().map(|r| r.channel).collect()
    }

    #[test]
    fn ssids_of_one_radio_are_one_access_point() {
        let list = networks(&[
            ([2, 1, 0x10], 2412, -50, 0),
            ([6, 1, 0x11], 2412, -52, 0), // guest network
            ([2, 1, 0x14], 5180, -50, 0), // its 5 GHz radio
            ([2, 9, 0x10], 2412, -50, 0), // another device
            ([2, 1, 0x80], 2412, -50, 0), // same maker, far apart
        ]);
        let g = groups(&list);
        assert_eq!(g[0], g[1]);
        assert!(g[2] != g[0] && g[3] != g[0] && g[4] != g[0]);
        // Own guest network is no overlap; the other two are.
        assert_eq!(overlaps(&list, &g, 0), 2);
        assert_eq!(overlaps(&list, &g, 3), 2);
    }

    #[test]
    fn hidden_networks_find_their_access_point() {
        let mut list = networks(&[
            ([2, 1, 0x10], 2412, -50, 0),
            ([6, 1, 0x11], 2412, -52, 0), // hidden, same radio
            ([2, 1, 0x14], 5180, -50, 0), // hidden, other band
            ([2, 1, 0x18], 2462, -50, 0), // hidden, other channel of the same band
            ([2, 9, 0x10], 2412, -40, 0), // another device
        ]);
        (1..4).for_each(|i| list[i].ssid.clear());
        let g = groups(&list);
        let found: Vec<_> = (0..5).map(|i| kin(&list, &g, i)).collect();
        assert_eq!(found, [None, Some(0), Some(0), None, None]);
    }

    #[test]
    fn candidate_blocks_are_valid() {
        let list = |b, w| candidates(b, w).map(|(c, _)| c).collect::<Vec<_>>();
        assert_eq!(list(Band::Ghz2, 20), [1, 6, 11]);
        assert_eq!(list(Band::Ghz5, 80), [36, 52, 100, 132, 149]);
        assert_eq!(list(Band::Ghz5, 160), [36]);
        assert_eq!(list(Band::Ghz5, 40), [36, 44, 52, 60, 100, 108, 132, 140, 149, 157]);
        assert_eq!(list(Band::Ghz6, 160), [1, 33, 65]);
        let (_, span) = candidates(Band::Ghz5, 80).next().unwrap();
        assert_eq!(span, Span::new(5210, 80));
        let high = candidates(Band::Ghz6, 80).map(|(_, s)| s.high()).max();
        assert_eq!(high, Some(6425));
    }

    #[test]
    fn crowded_upper_5_ghz_moves_to_the_free_lower_block() {
        // Two strong 80 MHz access points and a weak one, all on 149-161.
        let list = networks(&[
            ([2, 1, 0], 5745, -42, 155),
            ([2, 2, 0], 5785, -43, 155),
            ([2, 3, 0], 5805, -69, 155),
        ]);
        let a = advise(&list, &groups(&list), Band::Ghz5, Some(0));
        let now = a.current.as_ref().unwrap();
        assert_eq!((now.channel, now.last, now.neighbors, now.strongest), (149, 161, 2, Some(1)));
        assert_eq!(a.width, 80);
        // 36-48 is as empty as the DFS blocks, but has no radar to give way to.
        let best = a.better().unwrap();
        assert_eq!((best.channel, best.last, best.dfs), (36, 48, false));
        assert_eq!(best.crowding(), Crowding::Free);
        assert_eq!(a.ranking.last().unwrap().first, 149);
    }

    #[test]
    fn a_shared_block_uses_the_same_primary_channel() {
        let list = networks(&[([2, 2, 0], 5785, -50, 155)]);
        let a = advise(&list, &groups(&list), Band::Ghz5, None);
        let shared = a.ranking.iter().find(|r| r.first == 149).unwrap();
        assert_eq!((shared.channel, shared.last), (157, 161));
        // Free blocks start with their first channel.
        assert_eq!((a.ranking[0].channel, a.ranking[0].first), (36, 36));
    }

    #[test]
    fn a_good_channel_is_kept() {
        let list = networks(&[([2, 1, 0], 2412, -40, 0), ([2, 2, 0], 2462, -60, 0)]);
        let a = advise(&list, &groups(&list), Band::Ghz2, Some(0));
        assert_eq!(a.better(), None);
        // On its own channel it does not count itself.
        assert_eq!(a.current.unwrap().neighbors, 0);
    }

    #[test]
    fn odd_channels_in_2_4_ghz_cost_both_sides() {
        // 4 overlaps 1 and 6; sharing 1 or 6 completely with one is better.
        let list = networks(&[
            ([2, 1, 0], 2427, -45, 0),
            ([2, 2, 0], 2412, -60, 0),
            ([2, 3, 0], 2437, -60, 0),
        ]);
        let a = advise(&list, &groups(&list), Band::Ghz2, Some(0));
        assert_eq!(a.current.as_ref().unwrap().neighbors, 2);
        assert_eq!(a.better().unwrap().channel, 11);
        let shared = a.ranking.iter().find(|r| r.channel == 1).unwrap();
        assert!(shared.score < a.current.as_ref().unwrap().score);
    }

    #[test]
    fn without_a_target_the_band_is_rated() {
        let list = networks(&[([2, 1, 0], 2412, -40, 0), ([2, 2, 0], 2462, -60, 0)]);
        let a = advise(&list, &groups(&list), Band::Ghz2, None);
        assert_eq!((a.current.is_none(), channels(&a)), (true, vec![6, 11, 1]));
        assert_eq!(advise(&[], &[], Band::Ghz6, None).ranking.len(), 6);
    }
}
