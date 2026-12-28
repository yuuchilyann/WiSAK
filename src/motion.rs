//! Experiment: guess from signal strength changes that something moves nearby.
//!
//! People reflect and absorb radio waves, so signals waver when somebody walks
//! around. So do they for many other reasons, and somebody sitting still or far
//! from the path changes nothing. This is a hint, never proof either way.

use std::collections::{HashMap, VecDeque};

/// Where readings come from, which decides how often they arrive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// The connected access point, twice a second.
    Link,
    /// Every access point found by back-to-back scans, seconds apart.
    Scan,
}

impl Source {
    /// Readings averaged for one verdict: about 7 and 20 seconds. Shorter windows
    /// gave more false alarms with made-up noise and noticed less.
    fn window(self) -> usize {
        match self {
            Source::Link => 14,
            Source::Scan => 4,
        }
    }

    /// Verdicts that describe the usual wavering; about a minute's worth.
    fn learning(self) -> usize {
        match self {
            Source::Link => 120,
            Source::Scan => 15,
        }
    }
}

/// Weak signals waver by themselves, so only the strongest few count.
const STRONGEST: usize = 8;
/// Changes below this many dB above the usual are never called movement.
const MARGIN: f32 = 0.5;
/// After learning, only every so many verdicts update the usual activity.
const FOLLOW: usize = 10;
const HISTORY: usize = 120;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum State {
    Waiting,
    /// Share of the learning done, 0 to 1.
    Learning(f32),
    Still,
    Moving,
}

#[derive(Debug, Default)]
pub struct Detector {
    source: Option<Source>,
    last: HashMap<[u8; 6], i32>,
    /// Change between neighboring readings, in dB.
    steps: VecDeque<f32>,
    /// Activity while nothing seemed to move.
    usual: VecDeque<f32>,
    learned: bool,
    count: usize,
    moving: bool,
    history: VecDeque<f32>,
}

impl Detector {
    pub fn source(&self) -> Option<Source> {
        self.source
    }

    pub fn state(&self) -> State {
        match self.source {
            Some(_) if self.moving => State::Moving,
            Some(_) if self.learned => State::Still,
            Some(s) if !self.usual.is_empty() => {
                State::Learning(self.usual.len() as f32 / s.learning() as f32)
            }
            _ => State::Waiting,
        }
    }

    /// Recent activity, oldest first; above 1 counts as movement.
    pub fn history(&self) -> impl ExactSizeIterator<Item = f32> {
        self.history.iter().copied()
    }

    /// Add one reading of (BSSID, dBm) per access point.
    pub fn feed(&mut self, source: Source, readings: &[([u8; 6], i32)]) {
        if self.source != Some(source) {
            *self = Detector { source: Some(source), ..Default::default() };
        }
        let mut readings = readings.to_vec();
        readings.sort_by_key(|(_, dbm)| -dbm);
        readings.truncate(STRONGEST);
        let changes: Vec<f32> = readings
            .iter()
            .filter_map(|(id, dbm)| Some(self.last.get(id)?.abs_diff(*dbm) as f32))
            .collect();
        self.last = readings.into_iter().collect();
        if changes.is_empty() {
            return;
        }
        push(&mut self.steps, mean(&changes), source.window());
        if self.steps.len() < source.window() {
            return;
        }
        let activity = mean(self.steps.make_contiguous());
        if self.learned {
            let limit = limit(&self.usual);
            self.moving = activity > limit;
            push(&mut self.history, activity / limit, HISTORY);
        }
        // Follow slow changes, but so slowly that lasting movement, part of
        // which stays below the limit, does not become the usual.
        self.count = (self.count + 1) % FOLLOW;
        if !self.learned || (!self.moving && self.count == 0) {
            push(&mut self.usual, activity, source.learning());
            self.learned |= self.usual.len() == source.learning();
        }
    }
}

fn push(list: &mut VecDeque<f32>, value: f32, keep: usize) {
    list.push_back(value);
    while list.len() > keep {
        list.pop_front();
    }
}

fn mean(list: &[f32]) -> f32 {
    list.iter().sum::<f32>() / list.len().max(1) as f32
}

fn median(mut list: Vec<f32>) -> f32 {
    list.sort_by(f32::total_cmp);
    list.get(list.len() / 2).copied().unwrap_or(0.0)
}

/// Median and median deviation: a little movement while learning does no harm.
fn limit(usual: &VecDeque<f32>) -> f32 {
    let middle = median(usual.iter().copied().collect());
    let deviation = 1.48 * median(usual.iter().map(|x| (x - middle).abs()).collect());
    middle + (4.0 * deviation).max(MARGIN)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Made-up readings: noise of up to `wave` dB around a fixed level.
    fn noise(seed: &mut u32, wave: i32) -> i32 {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 17;
        *seed ^= *seed << 5;
        (*seed >> 8) as i32 % (2 * wave + 1) - wave
    }

    fn run(d: &mut Detector, source: Source, ids: u8, wave: i32, count: usize) -> usize {
        let mut seed = 0x9e37_79b9 ^ count as u32;
        let mut moving = 0;
        for _ in 0..count {
            let list: Vec<_> = (0..ids)
                .map(|i| ([2, 0, 0, 0, 0, i], -50 - i32::from(i) + noise(&mut seed, wave)))
                .collect();
            d.feed(source, &list);
            moving += usize::from(d.state() == State::Moving);
        }
        moving
    }

    #[test]
    fn learns_then_reacts_to_stronger_changes() {
        for (source, ids) in [(Source::Link, 1), (Source::Scan, 6)] {
            let mut d = Detector::default();
            assert_eq!(d.state(), State::Waiting);
            assert_eq!(run(&mut d, source, ids, 1, 20.min(source.learning())), 0);
            assert!(matches!(d.state(), State::Learning(_)), "{source:?}");
            run(&mut d, source, ids, 1, source.learning());
            let quiet = run(&mut d, source, ids, 1, 1000);
            assert!(quiet < 20, "{source:?}: {quiet} of 1000 while still");
            let busy = run(&mut d, source, ids, 5, 40);
            assert!(busy > 30, "{source:?}: {busy} of 40 while moving");
            // Calms down again.
            run(&mut d, source, ids, 1, 20);
            assert_eq!(d.state(), State::Still);
        }
    }

    #[test]
    fn a_level_change_alone_is_not_lasting_movement() {
        let mut d = Detector::default();
        let id = [2, 0, 0, 0, 0, 1];
        (0..200).for_each(|_| d.feed(Source::Link, &[(id, -50)]));
        assert_eq!(d.state(), State::Still);
        (0..20).for_each(|_| d.feed(Source::Link, &[(id, -56)]));
        assert_eq!(d.state(), State::Still);
    }

    #[test]
    fn another_source_starts_over() {
        let mut d = Detector::default();
        run(&mut d, Source::Link, 1, 1, 200);
        d.feed(Source::Scan, &[([2, 0, 0, 0, 0, 1], -50)]);
        assert_eq!(d.state(), State::Waiting);
        // Nothing in common with the reading before: no verdict.
        d.feed(Source::Scan, &[([2, 0, 0, 0, 0, 2], -50)]);
        d.feed(Source::Scan, &[]);
        assert_eq!(d.state(), State::Waiting);
    }
}
