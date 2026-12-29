//! What the window and the terminal program show, and what the user can do in
//! both. They differ only in how they draw it.

use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use rust_i18n::t;

use crate::advice::{self, Advice, Crowding, Rating};
use crate::channel::Band;
use crate::model::{self, Network};
use crate::motion::{self, Detector};
use crate::scan::{
    self, Adapter, AdapterId, AdapterStatus, DisabledAdapter, EnableError, Presence, Radio,
    ScanError,
};
use crate::worker::{ActionError, Command, Update, Wake, Worker};

/// Show movement at least this long, so that a short one is not missed.
const MOVING_SHOWN: Duration = Duration::from_secs(4);

pub const BANDS: [Band; 3] = [Band::Ghz2, Band::Ghz5, Band::Ghz6];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortKey {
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
pub struct Source {
    pub status: AdapterStatus,
    pub error: Option<ScanError>,
    pub networks: Vec<Network>,
    /// Networks in the order first seen; the position in a band picks the color.
    pub seen: Vec<(Band, [u8; 6])>,
}

/// The adapter to use: the user's choice while it is plugged in, otherwise the
/// one in use, otherwise the newest one that is on.
pub fn pick(
    adapters: &[AdapterStatus],
    preferred: Option<AdapterId>,
    current: Option<AdapterId>,
) -> Option<AdapterId> {
    let present = |id: &AdapterId| adapters.iter().any(|a| a.id == *id);
    let best = || adapters.iter().rev().max_by_key(|a| (a.radio == Radio::On, a.generation));
    preferred.filter(present).or(current.filter(present)).or_else(|| best().map(|a| a.id))
}

/// Generation, 6 GHz and state of an adapter, for the menu.
pub fn describe(a: &AdapterStatus) -> String {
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
pub enum Action {
    None,
    Busy,
    Failed(ActionError),
}

pub struct Session {
    worker: Worker,
    pub sources: Vec<Source>,
    pub current: usize,
    /// Adapter the user picked, kept while it is unplugged.
    pub preferred: Option<AdapterId>,
    pub disabled: Vec<DisabledAdapter>,
    /// The hardware state has been read at least once.
    pub detected: bool,
    pub action: Action,
    /// Adapter to turn off once the user confirms losing its connection.
    pub confirm_off: Option<AdapterId>,
    /// Failure that concerns no single adapter.
    pub error: Option<ScanError>,
    pub band: Band,
    /// Open on the band with networks, until the user picks one.
    pub band_chosen: bool,
    pub selected: Option<[u8; 6]>,
    /// Names the user gave to access points, by BSSID.
    pub aliases: BTreeMap<[u8; 6], String>,
    pub filter: String,
    pub sort: (SortKey, bool),
    pub hide_names: bool,
    pub paused: bool,
    /// The movement experiment, while it is switched on.
    pub motion: Option<Detector>,
    pub last_motion: Option<Instant>,
    pub scanning: bool,
    pub last_scan: Option<Instant>,
}

impl Session {
    /// `demo` picks pretended hardware, see [`crate::demo::presence`].
    pub fn new(wake: Wake, demo: Option<String>) -> Session {
        Session {
            worker: Worker::start(wake, demo),
            sources: Vec::new(),
            current: 0,
            preferred: None,
            disabled: Vec::new(),
            detected: false,
            action: Action::None,
            confirm_off: None,
            error: None,
            band: Band::Ghz2,
            band_chosen: false,
            selected: None,
            aliases: BTreeMap::new(),
            filter: String::new(),
            sort: (SortKey::Signal, false),
            hide_names: false,
            paused: false,
            motion: None,
            last_motion: None,
            scanning: false,
            last_scan: None,
        }
    }

    /// The adapter in use.
    pub fn source(&self) -> Option<&Source> {
        self.sources.get(self.current)
    }

    pub fn radio_on(&self) -> bool {
        self.source().is_some_and(|s| s.status.radio == Radio::On)
    }

    pub fn receive(&mut self) {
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
    pub fn relearn(&mut self) {
        self.last_motion = None;
        if let Some(d) = &mut self.motion {
            *d = Detector::default();
        }
    }

    pub fn set_motion(&mut self, on: bool) {
        self.motion = on.then(Detector::default);
        self.last_motion = None;
        let _ = self.worker.commands.send(Command::Motion(on));
    }

    pub fn act(&mut self, command: Command) {
        self.action = Action::Busy;
        let _ = self.worker.commands.send(command);
    }

    /// Turning WiFi off drops its connection, so ask first if there is one.
    pub fn turn_off(&mut self) {
        let status = &self.sources[self.current].status;
        let others = scan::SHARED_RADIO && self.sources.iter().any(|s| s.status.connected);
        if status.connected || others {
            self.confirm_off = Some(status.id);
        } else {
            self.act(Command::Radio(status.id, false));
        }
    }

    /// The user confirmed losing the connection.
    pub fn confirm(&mut self) {
        if let Some(id) = self.confirm_off.take() {
            self.act(Command::Radio(id, false));
        }
    }

    pub fn scan_now(&self) {
        let _ = self.worker.commands.send(Command::ScanNow);
    }

    pub fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
        let _ = self.worker.commands.send(Command::Pause(paused));
        if paused && self.motion.is_some() {
            self.set_motion(false);
        }
    }

    /// Use another adapter from now on.
    pub fn choose_adapter(&mut self, id: AdapterId) {
        let before = self.source().map(|s| s.status.id);
        self.preferred = Some(id);
        self.action = Action::None;
        self.use_adapter(Some(id), before);
    }

    pub fn choose_band(&mut self, band: Band) {
        self.band = band;
        self.band_chosen = true;
        self.selected = None;
    }

    pub fn name(&self, n: &Network) -> String {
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
    pub fn device(&self, i: usize, groups: &[usize]) -> String {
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

    /// Why the last switch failed, if it did.
    pub fn action_failure(&self) -> Option<Cow<'static, str>> {
        let Action::Failed(e) = &self.action else { return None };
        Some(match e {
            ActionError::Enable(EnableError::Cancelled) => t!("action.cancelled"),
            ActionError::Enable(EnableError::Failed(code)) => t!("action.failed", code = code),
            ActionError::Radio(ScanError::Os(code)) => t!("action.failed", code = code),
            ActionError::Radio(_) => t!("action.failed_plain"),
        })
    }

    /// Failure of the adapter in use, or of the system as a whole.
    pub fn failure(&self) -> Option<&ScanError> {
        self.error.as_ref().or(self.source().and_then(|s| s.error.as_ref()))
    }

    /// Title and explanation when there is nothing to show; the explanation may
    /// be empty.
    pub fn problem(&self) -> Option<(Cow<'static, str>, Cow<'static, str>)> {
        let error = self.failure();
        let radio = self.source().map(|s| s.status.radio);
        Some(match (error, radio) {
            (_, Some(Radio::Off)) => (t!("problem.radio"), t!("problem.radio_detail")),
            (_, Some(Radio::HardwareOff)) => (t!("problem.radio"), t!("problem.switch_detail")),
            // The state is about to follow; the scan just noticed it first.
            (Some(ScanError::RadioOff), _) => (t!("problem.radio"), "".into()),
            (Some(ScanError::LocationDenied), _) => (t!("problem.location"), location_detail()),
            (Some(ScanError::ServiceStopped), _) => (service_title(), service_detail()),
            (Some(ScanError::Unsupported), _) => (t!("problem.platform"), "".into()),
            (Some(ScanError::Os(code)), _) => (t!("problem.other", code = code), "".into()),
            (None, None) if !self.detected => (t!("problem.detecting"), "".into()),
            (None, None) if !self.disabled.is_empty() => {
                (t!("problem.disabled"), t!("problem.disabled_detail"))
            }
            (None, None) => (t!("problem.no_adapter"), t!("problem.no_adapter_detail")),
            (None, Some(_)) if self.last_scan.is_none() => (t!("problem.first_scan"), "".into()),
            (None, Some(_)) => return None,
        })
    }

    pub fn band_label(&self, band: Band) -> Cow<'static, str> {
        let source = self.source();
        let count = source.map_or(0, |s| s.networks.iter().filter(|n| n.band == band).count());
        let blind =
            band == Band::Ghz6 && count == 0 && source.is_some_and(|s| s.status.cannot_see_6ghz());
        if blind {
            t!("band.tab_blind", band = band.label())
        } else {
            t!("band.tab", band = band.label(), n = count)
        }
    }

    /// Why the band in view is empty.
    pub fn band_empty(&self) -> Cow<'static, str> {
        match self.band {
            Band::Ghz6 if self.source().is_some_and(|s| s.status.cannot_see_6ghz()) => {
                t!("band.blind_6")
            }
            Band::Ghz6 => t!("band.empty_6"),
            _ => t!("band.empty"),
        }
    }

    /// Text and mood of the movement experiment, while it is on.
    pub fn motion_text(&self) -> Option<(Mood, Cow<'static, str>)> {
        let state = self.motion.as_ref()?.state();
        Some(match state {
            _ if self.moved_just_now() => (Mood::Warn, t!("motion.moving")),
            motion::State::Moving => (Mood::Warn, t!("motion.moving")),
            motion::State::Still => (Mood::Good, t!("motion.still")),
            motion::State::Learning(done) => {
                let percent = (done * 100.0) as u32;
                (Mood::Quiet, t!("motion.learning", percent = percent))
            }
            motion::State::Waiting => (Mood::Quiet, t!("motion.waiting")),
        })
    }

    fn moved_just_now(&self) -> bool {
        self.last_motion.is_some_and(|t| t.elapsed() < MOVING_SHOWN)
    }

    /// When it last moved, unless that is what `motion_text` says anyway.
    pub fn motion_last(&self) -> Option<Cow<'static, str>> {
        let secs = self.last_motion.filter(|_| !self.moved_just_now())?.elapsed().as_secs();
        Some(if secs < 60 {
            t!("motion.last_secs", n = secs)
        } else {
            t!("motion.last_mins", n = secs / 60)
        })
    }

    /// What the movement experiment cannot do.
    pub fn motion_note(&self) -> String {
        let note = t!("motion.warning").into_owned();
        match self.motion.as_ref().and_then(Detector::source) {
            Some(motion::Source::Scan) => format!("{note} {}", t!("motion.slow")),
            _ => note,
        }
    }

    /// Number that picks a network's color; it stays the same between scans.
    pub fn color(&self, n: &Network) -> usize {
        let mut band = self.source().into_iter().flat_map(|s| &s.seen).filter(|s| s.0 == n.band);
        band.position(|(_, b)| *b == n.bssid).unwrap_or(0)
    }

    /// Networks in the band in view as (index, access points overlapping it).
    pub fn in_band(&self, groups: &[usize]) -> Vec<(usize, usize)> {
        let Some(source) = self.source() else { return Vec::new() };
        (0..source.networks.len())
            .filter(|i| source.networks[*i].band == self.band)
            .map(|i| (i, advice::overlaps(&source.networks, groups, i)))
            .collect()
    }

    /// The network the advice is about: the selected one, otherwise the
    /// connected one.
    pub fn target(&self) -> Option<usize> {
        let wanted = |n: &Network| match self.selected {
            Some(id) => n.bssid == id,
            None => n.connected,
        };
        self.source()?.networks.iter().position(|n| n.band == self.band && wanted(n))
    }

    /// The overlapping access points of a rated channel in one sentence.
    pub fn reason(&self, r: &Rating) -> String {
        let networks = &self.sources[self.current].networks;
        let why = match r.strongest {
            None => t!("advice.nobody"),
            Some(s) => t!(
                "advice.neighbors",
                n = r.neighbors,
                name = self.name(&networks[s]),
                rssi = networks[s].rssi
            ),
        };
        if r.dfs { format!("{why} · {}", t!("advice.dfs")) } else { why.into_owned() }
    }

    /// Everything worth saying about the network in use, after its name and
    /// channel: whether to move, and hints.
    pub fn verdict(
        &self,
        advice: &Advice,
        target: usize,
        groups: &[usize],
    ) -> Vec<(Mood, Cow<'static, str>)> {
        let mut said = vec![match advice.better() {
            Some(best) => (Mood::Good, t!("advice.switch", channel = channels(best))),
            None => (Mood::Good, t!("advice.stay")),
        }];
        let siblings = groups.iter().filter(|g| **g == groups[target]).count() - 1;
        if siblings > 0 {
            said.push((Mood::Quiet, t!("advice.siblings", n = siblings)));
        }
        if self.band == Band::Ghz2 && self.sources[self.current].networks[target].span.width > 20 {
            said.push((Mood::Warn, t!("advice.narrow")));
        }
        said
    }

    /// Apply the filter and the order the user chose.
    pub fn arrange(&self, rows: &mut Vec<(usize, usize)>, groups: &[usize]) {
        let Some(source) = self.source() else { return };
        let needle = self.filter.trim().to_lowercase();
        rows.retain(|(i, _)| {
            let n = &source.networks[*i];
            needle.is_empty()
                || self.name(n).to_lowercase().contains(&needle)
                || n.bssid_label(self.hide_names).contains(&needle)
                || self.device(*i, groups).to_lowercase().contains(&needle)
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
    }
}

/// How a text should feel; each interface has its own colors for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mood {
    Good,
    Warn,
    Bad,
    Quiet,
}

pub fn crowding(r: &Rating) -> (Mood, Cow<'static, str>) {
    match r.crowding() {
        Crowding::Free => (Mood::Good, t!("crowding.free")),
        Crowding::Low => (Mood::Good, t!("crowding.low")),
        Crowding::Medium => (Mood::Warn, t!("crowding.medium")),
        Crowding::High => (Mood::Bad, t!("crowding.high")),
    }
}

/// What the question before turning WiFi off warns about.
pub fn confirm_detail() -> Cow<'static, str> {
    if scan::SHARED_RADIO { t!("radio.confirm_all") } else { t!("radio.confirm_detail") }
}

fn service_title() -> Cow<'static, str> {
    if cfg!(target_os = "linux") {
        t!("problem.service_linux_title")
    } else {
        t!("problem.service")
    }
}

fn service_detail() -> Cow<'static, str> {
    if cfg!(target_os = "linux") {
        t!("problem.service_linux")
    } else {
        t!("problem.service_detail")
    }
}

/// "36", or "36 (36–48)" for a block of several channels.
pub fn channels(r: &Rating) -> String {
    if r.first == r.last {
        r.channel.to_string()
    } else {
        format!("{} ({}–{})", r.channel, r.first, r.last)
    }
}

#[cfg(not(target_os = "macos"))]
fn location_detail() -> Cow<'static, str> {
    t!("problem.location_detail")
}

#[cfg(target_os = "macos")]
fn location_detail() -> Cow<'static, str> {
    match scan::permission() {
        scan::Permission::NotAnApp => t!("problem.location_app"),
        _ => t!("problem.location_mac"),
    }
}

/// One "BSSID in hex, tab, name" per line.
pub fn write_aliases(aliases: &BTreeMap<[u8; 6], String>) -> String {
    let line = |(id, name): (&[u8; 6], &String)| {
        let id: String = id.iter().map(|b| format!("{b:02x}")).collect();
        let name: String = name.chars().filter(|c| !c.is_control()).collect();
        format!("{id}\t{}\n", name.trim())
    };
    aliases.iter().map(line).collect()
}

pub fn read_aliases(text: &str) -> BTreeMap<[u8; 6], String> {
    let line = |l: &str| {
        let (id, name) = l.split_once('\t')?;
        let id = u64::from_str_radix(id, 16).ok()?.to_be_bytes();
        let bssid = id.last_chunk::<6>()?;
        (!name.is_empty()).then(|| (*bssid, name.to_string()))
    };
    text.lines().filter_map(line).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ie::Generation;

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
