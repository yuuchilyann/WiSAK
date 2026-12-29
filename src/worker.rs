//! Background thread that watches the WiFi hardware and scans, so the interface
//! never waits for the driver.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

use crate::demo;
use crate::motion::Source;
use crate::scan::{
    self, Adapter, AdapterId, AdapterStatus, EnableError, Presence, Radio, ScanError,
};

/// Scanning can add latency to the current connection, so not too often.
const INTERVAL: Duration = Duration::from_secs(15);
/// While watching for movement the connection is read directly, and scans would
/// only disturb it.
const LINKED_INTERVAL: Duration = Duration::from_secs(60);
/// Without a connection scans are all there is; leave a short break.
const QUICK_INTERVAL: Duration = Duration::from_secs(1);
const SAMPLE: Duration = Duration::from_millis(500);
/// How often to look for adapters that appeared, vanished or were switched.
const WATCH: Duration = Duration::from_secs(2);
/// An adapter that was just turned on needs a moment before it finds anything.
const SETTLE: Duration = Duration::from_secs(2);
const RETRIES: u8 = 4;

pub enum Command {
    ScanNow,
    Pause(bool),
    /// Send readings for the movement experiment.
    Motion(bool),
    /// Scan with this adapter from now on. Nothing is scanned before.
    Select(Option<AdapterId>),
    Radio(AdapterId, bool),
    /// Enable the disabled device with this instance ID.
    Enable(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActionError {
    Radio(ScanError),
    Enable(EnableError),
}

pub enum Update {
    Presence(Result<Presence, ScanError>),
    ScanStarted,
    ScanDone(Result<Vec<Adapter>, ScanError>),
    Readings(Source, Vec<([u8; 6], i32)>),
    /// A `Radio` or `Enable` command finished.
    Action(Result<(), ActionError>),
}

/// Called after every update, from another thread.
pub type Wake = Arc<dyn Fn() + Send + Sync>;

pub struct Worker {
    pub commands: Sender<Command>,
    pub updates: Receiver<Update>,
}

impl Worker {
    pub fn start(wake: Wake, demo: Option<String>) -> Worker {
        let (commands, inbox) = channel();
        let (outbox, updates) = channel();
        let out = Outbox { wake, sender: outbox };
        std::thread::spawn(move || {
            run(Backend { demo: demo.map(|k| demo::presence(&k)) }, &inbox, &out)
        });
        Worker { commands, updates }
    }
}

#[derive(Clone)]
struct Outbox {
    wake: Wake,
    sender: Sender<Update>,
}

impl Outbox {
    /// False when the interface is gone.
    fn send(&self, u: Update) -> bool {
        let sent = self.sender.send(u).is_ok();
        (self.wake)();
        sent
    }
}

/// The real system, or pretended hardware.
struct Backend {
    demo: Option<Presence>,
}

impl Backend {
    fn presence(&self) -> Result<Presence, ScanError> {
        match &self.demo {
            Some(p) => Ok(p.clone()),
            None => scan::presence(),
        }
    }

    fn scan(&self, id: AdapterId) -> Result<Vec<Adapter>, ScanError> {
        if self.demo.is_some() { Ok(demo::scan(id)) } else { scan::scan(true, Some(id)) }
    }

    fn signal(&self, id: AdapterId) -> Option<i32> {
        if self.demo.is_some() { Some(demo::signal()) } else { scan::signal(id) }
    }

    fn set_radio(&mut self, id: AdapterId, on: bool) -> Result<(), ScanError> {
        if let Some(p) = &mut self.demo {
            for a in p.adapters.iter_mut().filter(|a| a.id == id) {
                a.radio = if on { Radio::On } else { Radio::Off };
                a.connected = false;
            }
            return Ok(());
        }
        scan::set_radio(id, on)
    }

    fn enable(&mut self, instance: String, out: &Outbox) {
        if let Some(p) = &mut self.demo {
            p.disabled.clear();
            p.adapters.insert(0, demo::built_in(Radio::On));
            out.send(Update::Action(Ok(())));
            return;
        }
        // Waits for the User Account Control prompt, so not on this thread.
        let out = out.clone();
        std::thread::spawn(move || {
            let result = scan::enable_device(&instance).map_err(ActionError::Enable);
            out.send(Update::Action(result));
        });
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum Pace {
    #[default]
    Normal,
    Linked,
    Quick,
}

/// Decides when the next scan is due.
#[derive(Debug, Default)]
struct Schedule {
    next: Option<Instant>,
    paused: bool,
    pace: Pace,
    /// Quick repeats left while a newly usable adapter finds nothing.
    retries: u8,
}

impl Schedule {
    fn hardware_changed(&mut self, usable: bool, now: Instant) {
        self.retries = if usable { RETRIES } else { 0 };
        self.next = usable.then_some(now);
    }

    fn scanned(&mut self, found: bool, now: Instant) {
        self.next = if !found && self.retries > 0 {
            self.retries -= 1;
            Some(now + SETTLE)
        } else {
            self.retries = 0;
            (!self.paused).then_some(now + self.interval())
        };
    }

    fn interval(&self) -> Duration {
        match self.pace {
            Pace::Normal => INTERVAL,
            Pace::Linked => LINKED_INTERVAL,
            Pace::Quick => QUICK_INTERVAL,
        }
    }

    fn set_pace(&mut self, pace: Pace, now: Instant) {
        if pace != self.pace {
            self.pace = pace;
            self.next = self.next.map(|t| t.min(now + self.interval()));
        }
    }

    fn pause(&mut self, paused: bool, now: Instant) {
        self.paused = paused;
        self.next = (!paused).then_some(now);
    }

    fn due(&self, now: Instant) -> bool {
        self.next.is_some_and(|t| t <= now)
    }

    /// How long to wait for commands before looking again.
    fn wait(&self, now: Instant) -> Duration {
        self.next.map_or(WATCH, |t| t.saturating_duration_since(now).min(WATCH))
    }
}

/// Runs until the interface is gone.
fn run(mut backend: Backend, inbox: &Receiver<Command>, out: &Outbox) {
    let mut schedule = Schedule::default();
    let mut selected: Option<AdapterId> = None;
    let mut last = None;
    // The selected adapter as it was at the last look.
    let mut active: Option<AdapterStatus> = None;
    let mut look = Instant::now();
    let mut motion = false;
    loop {
        if look <= Instant::now() {
            let presence = backend.presence();
            let now = presence
                .as_ref()
                .ok()
                .and_then(|p| p.adapters.iter().find(|a| Some(a.id) == selected).cloned());
            // Changes to other adapters must not trigger a scan with this one.
            if now != active {
                let usable = now.as_ref().is_some_and(|a| a.radio == Radio::On);
                schedule.hardware_changed(usable, Instant::now());
                active = now;
            }
            if last.as_ref() != Some(&presence) {
                last = Some(presence.clone());
                if !out.send(Update::Presence(presence)) {
                    return;
                }
            }
            look = Instant::now() + WATCH;
        }
        let usable = active.as_ref().is_some_and(|a| a.radio == Radio::On);
        let linked = active.as_ref().filter(|a| motion && usable && a.connected);
        let signal = linked.and_then(|a| backend.signal(a.id));
        schedule.set_pace(
            match signal {
                Some(_) => Pace::Linked,
                None if motion => Pace::Quick,
                None => Pace::Normal,
            },
            Instant::now(),
        );
        if let Some(dbm) = signal
            && !out.send(Update::Readings(Source::Link, vec![([0; 6], dbm)]))
        {
            return;
        }
        if let Some(id) = selected.filter(|_| usable && schedule.due(Instant::now())) {
            if !out.send(Update::ScanStarted) {
                return;
            }
            let result = backend.scan(id);
            let found = result.as_ref().is_ok_and(|adapters| {
                adapters.iter().any(|a| a.result.as_ref().is_ok_and(|l| !l.is_empty()))
            });
            schedule.scanned(found, Instant::now());
            // A list that was not refreshed would look perfectly still.
            let readings = result.iter().flatten().filter(|a| a.fresh).flat_map(|a| &a.result);
            let readings = readings.flatten().map(|b| (b.bssid, b.rssi_dbm)).collect();
            if motion && signal.is_none() && !out.send(Update::Readings(Source::Scan, readings)) {
                return;
            }
            if !out.send(Update::ScanDone(result)) {
                return;
            }
            look = Instant::now();
        }
        let now = Instant::now();
        let mut wait = schedule.wait(now).min(look.saturating_duration_since(now));
        if signal.is_some() {
            wait = wait.min(SAMPLE);
        }
        let command = inbox.recv_timeout(wait);
        if command.is_ok() {
            look = Instant::now();
        }
        match command {
            Ok(Command::ScanNow) => schedule.next = Some(Instant::now()),
            Ok(Command::Select(id)) => selected = id,
            Ok(Command::Pause(paused)) => schedule.pause(paused, Instant::now()),
            Ok(Command::Motion(on)) => motion = on,
            Ok(Command::Radio(id, on)) => {
                let result = backend.set_radio(id, on).map_err(ActionError::Radio);
                if !out.send(Update::Action(result)) {
                    return;
                }
            }
            Ok(Command::Enable(instance)) => backend.enable(instance, out),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turning_on_scans_at_once_and_retries_while_empty() {
        let now = Instant::now();
        let mut s = Schedule::default();
        assert!(!s.due(now));
        s.hardware_changed(true, now);
        assert!(s.due(now));
        s.scanned(false, now);
        assert_eq!(s.next, Some(now + SETTLE));
        s.scanned(true, now);
        assert_eq!(s.next, Some(now + INTERVAL));
        // Empty results later on are normal and not retried quickly.
        s.scanned(false, now);
        assert_eq!(s.next, Some(now + INTERVAL));
    }

    #[test]
    fn watching_for_movement_changes_the_pace() {
        let now = Instant::now();
        let mut s = Schedule::default();
        s.scanned(true, now);
        s.set_pace(Pace::Quick, now);
        assert_eq!(s.next, Some(now + QUICK_INTERVAL));
        s.scanned(true, now);
        assert_eq!(s.next, Some(now + QUICK_INTERVAL));
        s.set_pace(Pace::Linked, now);
        s.scanned(true, now);
        assert_eq!(s.next, Some(now + LINKED_INTERVAL));
        s.set_pace(Pace::Normal, now);
        assert_eq!(s.next, Some(now + INTERVAL));
    }

    #[test]
    fn off_or_paused_never_scans_by_itself() {
        let now = Instant::now();
        let mut s = Schedule::default();
        s.hardware_changed(true, now);
        s.hardware_changed(false, now);
        assert!(!s.due(now + INTERVAL * 10));
        s.pause(true, now);
        s.scanned(true, now);
        assert_eq!(s.next, None);
        // Watching goes on while paused.
        assert_eq!(s.wait(now), WATCH);
        s.pause(false, now);
        assert!(s.due(now));
    }
}
