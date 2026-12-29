//! Linux backend. The kernel (nl80211) hands out scan results to everybody;
//! starting a scan and switching WiFi need rights, so NetworkManager is asked
//! to do that with its own tool, nmcli. It never connects or disconnects.

use std::fs;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::ie::Generation;

use super::{Adapter, AdapterId, AdapterStatus, Bss, Presence, Radio, ScanError};

// From linux/nl80211.h and linux/genetlink.h.
const CTRL_GETFAMILY: u8 = 3;
const CTRL_FAMILY_ID: u16 = 1;
const CTRL_FAMILY_NAME: u16 = 2;
const GET_WIPHY: u8 = 1;
const GET_INTERFACE: u8 = 5;
const GET_STATION: u8 = 17;
const GET_SCAN: u8 = 32;
const ATTR_WIPHY: u16 = 1;
const ATTR_IFINDEX: u16 = 3;
const ATTR_IFNAME: u16 = 4;
const ATTR_IFTYPE: u16 = 5;
const ATTR_MAC: u16 = 6;
const ATTR_STA_INFO: u16 = 21;
const ATTR_BANDS: u16 = 22;
const ATTR_BSS: u16 = 47;
const ATTR_SPLIT_DUMP: u16 = 174;
const TYPE_STATION: u32 = 2;

/// How long a switch may take to show up.
const SWITCHED: Duration = Duration::from_secs(3);

/// The attributes in a message, or in an attribute that holds others. Ends at
/// the first one that does not fit.
fn attributes(mut data: &[u8]) -> impl Iterator<Item = (u16, &[u8])> {
    std::iter::from_fn(move || {
        let head = data.first_chunk::<4>()?;
        let len = usize::from(u16::from_ne_bytes([head[0], head[1]]));
        let kind = u16::from_ne_bytes([head[2], head[3]]) & 0x3fff;
        let body = data.get(4..len)?;
        data = data.get(len.next_multiple_of(4)..).unwrap_or_default();
        Some((kind, body))
    })
}

fn find(data: &[u8], kind: u16) -> Option<&[u8]> {
    attributes(data).find(|(k, _)| *k == kind).map(|(_, body)| body)
}

fn number(data: &[u8], kind: u16) -> Option<u32> {
    let body = find(data, kind)?;
    match body.len() {
        1 => Some(body[0].into()),
        2 => Some(u16::from_ne_bytes(body.try_into().ok()?).into()),
        _ => Some(u32::from_ne_bytes(*body.first_chunk()?)),
    }
}

fn attribute(kind: u16, body: &[u8]) -> Vec<u8> {
    let mut a = ((body.len() + 4) as u16).to_ne_bytes().to_vec();
    a.extend(kind.to_ne_bytes());
    a.extend(body);
    a.resize(a.len().next_multiple_of(4), 0);
    a
}

/// What a received packet means for the exchange it belongs to.
#[derive(Debug, PartialEq, Eq)]
enum Progress {
    More,
    Done,
    Failed(i32),
}

/// Adds the attributes of each answer in a packet to `answers`.
fn read_packet(mut packet: &[u8], answers: &mut Vec<Vec<u8>>) -> Progress {
    while let Some(head) = packet.first_chunk::<16>() {
        let len = u32::from_ne_bytes([head[0], head[1], head[2], head[3]]) as usize;
        let Some(body) = packet.get(16..len) else { break };
        match i32::from(u16::from_ne_bytes([head[4], head[5]])) {
            libc::NLMSG_ERROR | libc::NLMSG_DONE => {
                let code = body.first_chunk().map_or(0, |c| i32::from_ne_bytes(*c));
                return if code < 0 { Progress::Failed(-code) } else { Progress::Done };
            }
            libc::NLMSG_NOOP => {}
            // Four bytes of generic netlink header come first.
            _ => answers.extend(body.get(4..).map(<[u8]>::to_vec)),
        }
        packet = packet.get(len.next_multiple_of(4)..).unwrap_or_default();
    }
    Progress::More
}

/// A connection to the kernel's WiFi configuration.
struct Kernel {
    socket: OwnedFd,
    family: u16,
}

impl Kernel {
    /// `None` when this kernel has no WiFi support loaded, which also means
    /// that there is no adapter.
    fn open() -> Result<Option<Kernel>, i32> {
        let last = || io::Error::last_os_error().raw_os_error().unwrap_or(0);
        // SAFETY: plain system call; the result is checked before it is owned.
        let fd = unsafe {
            libc::socket(
                libc::AF_NETLINK,
                libc::SOCK_RAW | libc::SOCK_CLOEXEC,
                libc::NETLINK_GENERIC,
            )
        };
        if fd < 0 {
            return Err(last());
        }
        // SAFETY: `fd` was just opened and nothing else owns it.
        let socket = unsafe { OwnedFd::from_raw_fd(fd) };
        let timeout = libc::timeval { tv_sec: 5, tv_usec: 0 };
        // SAFETY: the pointer and size describe `timeout`, which outlives the call.
        let set = unsafe {
            libc::setsockopt(
                fd,
                libc::SOL_SOCKET,
                libc::SO_RCVTIMEO,
                (&raw const timeout).cast(),
                size_of_val(&timeout) as libc::socklen_t,
            )
        };
        if set < 0 {
            return Err(last());
        }
        let mut kernel = Kernel { socket, family: libc::GENL_ID_CTRL as u16 };
        let name = attribute(CTRL_FAMILY_NAME, b"nl80211\0");
        let answers = match kernel.ask(CTRL_GETFAMILY, false, &name) {
            Err(libc::ENOENT) => return Ok(None),
            other => other?,
        };
        let family = answers.iter().find_map(|a| number(a, CTRL_FAMILY_ID));
        kernel.family = family.and_then(|f| f.try_into().ok()).ok_or(libc::EPROTO)?;
        Ok(Some(kernel))
    }

    /// Send a question and collect the attributes of every answer. `all` asks
    /// for a list instead of one item.
    fn ask(&self, command: u8, all: bool, attributes: &[u8]) -> Result<Vec<Vec<u8>>, i32> {
        let extra = if all { libc::NLM_F_DUMP } else { libc::NLM_F_ACK };
        let mut message = ((20 + attributes.len()) as u32).to_ne_bytes().to_vec();
        message.extend(self.family.to_ne_bytes());
        message.extend(((libc::NLM_F_REQUEST | extra) as u16).to_ne_bytes());
        message.extend([0; 8]);
        message.extend([command, 1, 0, 0]);
        message.extend(attributes);
        let last = || io::Error::last_os_error().raw_os_error().unwrap_or(0);
        let fd = self.socket.as_raw_fd();
        // SAFETY: the pointer and length describe `message`.
        if unsafe { libc::send(fd, message.as_ptr().cast(), message.len(), 0) } < 0 {
            return Err(last());
        }
        let mut answers = Vec::new();
        // The kernel sends no more than 32 KiB at a time.
        let mut buffer = vec![0u8; 1 << 16];
        loop {
            // SAFETY: the pointer and length describe `buffer`.
            let n = unsafe { libc::recv(fd, buffer.as_mut_ptr().cast(), buffer.len(), 0) };
            let Ok(n) = usize::try_from(n) else {
                match last() {
                    libc::EINTR => continue,
                    code => return Err(code),
                }
            };
            match read_packet(&buffer[..n], &mut answers) {
                Progress::More => {}
                Progress::Done => return Ok(answers),
                Progress::Failed(code) => return Err(code),
            }
        }
    }

    /// Adapters that can connect to networks, not access points or monitors.
    fn interfaces(&self) -> Result<Vec<Interface>, i32> {
        let answers = self.ask(GET_INTERFACE, true, &[])?;
        let mut list: Vec<Interface> = answers.iter().filter_map(|a| interface(a)).collect();
        list.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(list)
    }

    fn heard(&self, i: &Interface) -> Result<Vec<Heard>, i32> {
        let which = attribute(ATTR_IFINDEX, &i.index.to_ne_bytes());
        let answers = self.ask(GET_SCAN, true, &which)?;
        Ok(answers.iter().filter_map(|a| heard(find(a, ATTR_BSS)?)).collect())
    }

    fn abilities(&self, i: &Interface) -> Abilities {
        let mut which = attribute(ATTR_WIPHY, &i.wiphy.to_ne_bytes());
        // Without this the kernel leaves out what does not fit in one answer.
        which.extend(attribute(ATTR_SPLIT_DUMP, &[]));
        abilities(&self.ask(GET_WIPHY, true, &which).unwrap_or_default())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Interface {
    index: u32,
    wiphy: u32,
    name: String,
}

fn interface(a: &[u8]) -> Option<Interface> {
    if number(a, ATTR_IFTYPE)? != TYPE_STATION {
        return None;
    }
    let name = find(a, ATTR_IFNAME)?.split(|b| *b == 0).next()?;
    Some(Interface {
        index: number(a, ATTR_IFINDEX)?,
        wiphy: number(a, ATTR_WIPHY)?,
        name: String::from_utf8(name.to_vec()).ok()?,
    })
}

#[derive(Debug, Default, PartialEq, Eq)]
struct Abilities {
    generation: Option<Generation>,
    six: Option<bool>,
}

/// The description of one adapter comes in many pieces, bands included.
fn abilities(answers: &[Vec<u8>]) -> Abilities {
    const SIX: u16 = 3;
    let bands = answers.iter().filter_map(|a| find(a, ATTR_BANDS)).flat_map(attributes);
    let mut found = Abilities::default();
    let (mut any, mut six, mut usable) = (false, false, false);
    for (band, data) in bands {
        any = true;
        six |= band == SIX;
        for (kind, body) in attributes(data) {
            let generation = match kind {
                // Channels; the ones the region forbids are marked.
                1 => {
                    let open = |(_, f): (u16, &[u8])| find(f, 2).is_none();
                    usable |= band == SIX && attributes(body).any(open);
                    continue;
                }
                4 => Generation::Wifi4,
                8 => Generation::Wifi5,
                9 => {
                    let newest = |kind| attributes(body).any(|(_, d)| find(d, kind).is_some());
                    match () {
                        _ if newest(8) => Generation::Wifi7,
                        _ if newest(2) => Generation::Wifi6,
                        _ => continue,
                    }
                }
                _ => continue,
            };
            found.generation = found.generation.max(Some(generation));
        }
    }
    found.six = match (any, six, usable) {
        (true, false, _) => Some(false),
        (_, _, true) => Some(true),
        // It has 6 GHz, but not in the region that is set.
        _ => None,
    };
    found
}

struct Heard {
    bss: Bss,
    age: Duration,
}

/// One access point from the kernel's list. The elements are as received, so
/// nothing in them can be trusted.
fn heard(b: &[u8]) -> Option<Heard> {
    const PRIVACY: u32 = 1 << 4;
    let signal = match (number(b, 7), number(b, 8)) {
        (Some(mbm), _) => mbm as i32 / 100,
        // Only a quality from 0 to 100.
        (None, Some(quality)) => quality.min(100) as i32 / 2 - 100,
        _ => return None,
    };
    let elements = find(b, 6).or_else(|| find(b, 11)).unwrap_or_default();
    Some(Heard {
        bss: Bss {
            ssid: ssid(elements).to_vec(),
            bssid: *find(b, 1)?.first_chunk()?,
            rssi_dbm: signal,
            primary_khz: number(b, 2)?.checked_mul(1000)?,
            privacy: number(b, 5).unwrap_or(0) & PRIVACY != 0,
            ies: elements.to_vec(),
            summary: None,
            // Zero means only authenticated.
            connected: number(b, 9) == Some(1),
        },
        age: Duration::from_millis(number(b, 10).unwrap_or(0).into()),
    })
}

fn ssid(mut elements: &[u8]) -> &[u8] {
    while let [id, len, rest @ ..] = elements {
        let Some((body, next)) = rest.split_at_checked(usize::from(*len)) else { break };
        if *id == 0 {
            return body;
        }
        elements = next;
    }
    &[]
}

/// Leaves out what a finished scan did not find again. Returns whether there
/// was such a scan; otherwise everything the kernel remembers is kept.
fn newest(mut list: Vec<Heard>, since: Option<Duration>) -> (bool, Vec<Bss>) {
    let recent = |h: &Heard| since.is_some_and(|s| h.age <= s);
    // The connected one is heard all the time, also without a scan.
    let fresh = list.iter().any(|h| !h.bss.connected && recent(h));
    if fresh {
        list.retain(|h| h.bss.connected || recent(h));
    }
    (fresh, list.into_iter().map(|h| h.bss).collect())
}

/// The interface name ("wlan0") as a number. Its address may be random.
fn id(name: &str) -> AdapterId {
    name.bytes().fold(0, |id, b| (id << 8) | AdapterId::from(b))
}

fn label(name: &str) -> String {
    format!("Wi-Fi ({name})")
}

/// State of the switches that affect one adapter: its own and those of the
/// computer, which have other names than "phy0".
fn radio(switches: &Path, wiphy: u32) -> Radio {
    let read = |p: &Path, file| fs::read_to_string(p.join(file)).unwrap_or_default();
    let mut state = Radio::On;
    for entry in fs::read_dir(switches).into_iter().flatten().flatten() {
        let path = entry.path();
        let name = read(&path, "name");
        let own = name.trim() == format!("phy{wiphy}");
        if read(&path, "type").trim() != "wlan" || !own && name.starts_with("phy") {
            continue;
        }
        if read(&path, "hard").trim() == "1" {
            return Radio::HardwareOff;
        }
        if read(&path, "soft").trim() == "1" {
            state = Radio::Off;
        }
    }
    state
}

fn radio_of(i: &Interface) -> Radio {
    radio(Path::new("/sys/class/rfkill"), i.wiphy)
}

fn failed(code: i32) -> ScanError {
    ScanError::Os(code.into())
}

pub fn presence() -> Result<Presence, ScanError> {
    let Some(kernel) = Kernel::open().map_err(failed)? else { return Ok(Presence::default()) };
    let adapters = kernel.interfaces().map_err(failed)?.into_iter().map(|i| {
        let Abilities { generation, six } = kernel.abilities(&i);
        let state = fs::read_to_string(format!("/sys/class/net/{}/operstate", i.name));
        let radio = radio_of(&i);
        AdapterStatus {
            id: id(&i.name),
            name: label(&i.name),
            generation,
            six,
            radio,
            connected: radio == Radio::On && state.is_ok_and(|s| s.trim() == "up"),
        }
    });
    Ok(Presence { adapters: adapters.collect(), disabled: Vec::new() })
}

/// Scan with one adapter, or with every one in turn. `request` false lists what
/// the kernel already knows.
pub fn scan(request: bool, only: Option<AdapterId>) -> Result<Vec<Adapter>, ScanError> {
    let Some(kernel) = Kernel::open().map_err(failed)? else { return Ok(Vec::new()) };
    let all = kernel.interfaces().map_err(failed)?;
    let chosen = all.into_iter().filter(|i| only.is_none_or(|o| o == id(&i.name)));
    Ok(chosen
        .map(|i| {
            let (fresh, result) = scan_one(&kernel, &i, request);
            let generation = kernel.abilities(&i).generation;
            Adapter { id: id(&i.name), name: label(&i.name), fresh, generation, result }
        })
        .collect())
}

fn scan_one(kernel: &Kernel, i: &Interface, request: bool) -> (bool, Result<Vec<Bss>, ScanError>) {
    if radio_of(i) != Radio::On {
        return (false, Err(ScanError::RadioOff));
    }
    let start = Instant::now();
    // Waits for the scan, for at most 15 seconds. The kernel tells more about
    // the networks than nmcli prints, so only whether it ran matters.
    let asked = request
        && nmcli(&["-t", "-f", "BSSID", "device", "wifi", "list", "ifname", &i.name])
            .args(["--rescan", "yes"])
            .status()
            .is_ok_and(|s| s.success());
    let list = match kernel.heard(i) {
        Ok(list) => list,
        Err(code) => return (false, Err(failed(code))),
    };
    if list.is_empty() && request && !asked {
        return (false, Err(ScanError::ServiceStopped));
    }
    let (fresh, list) = newest(list, asked.then(|| start.elapsed()));
    (fresh, Ok(list))
}

fn nmcli(args: &[&str]) -> Command {
    let mut command = Command::new("nmcli");
    command.args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    command
}

/// Signal of the current connection in dBm, without a scan.
pub fn signal(wanted: AdapterId) -> Option<i32> {
    let kernel = Kernel::open().ok()??;
    let i = kernel.interfaces().ok()?.into_iter().find(|i| id(&i.name) == wanted)?;
    let bssid = kernel.heard(&i).ok()?.into_iter().find(|h| h.bss.connected)?.bss.bssid;
    let mut which = attribute(ATTR_IFINDEX, &i.index.to_ne_bytes());
    which.extend(attribute(ATTR_MAC, &bssid));
    let answers = kernel.ask(GET_STATION, false, &which).ok()?;
    answers.iter().find_map(|a| station_signal(a))
}

fn station_signal(a: &[u8]) -> Option<i32> {
    let dbm = i32::from(number(find(a, ATTR_STA_INFO)?, 7)? as u8 as i8);
    (-120..0).contains(&dbm).then_some(dbm)
}

/// NetworkManager has one switch for all adapters.
pub fn set_radio(wanted: AdapterId, on: bool) -> Result<(), ScanError> {
    let code = |e: io::Error| failed(e.raw_os_error().unwrap_or(0));
    let done = nmcli(&["radio", "wifi", if on { "on" } else { "off" }]).status().map_err(code)?;
    if !done.success() {
        return Err(ScanError::Os(done.code().unwrap_or(0).into()));
    }
    // It reports success before the switch happens, and also when the user
    // may not use it.
    let kernel = Kernel::open().map_err(failed)?.ok_or(failed(libc::ENODEV))?;
    let end = Instant::now() + SWITCHED;
    loop {
        let list = kernel.interfaces().map_err(failed)?;
        let i = list.iter().find(|i| id(&i.name) == wanted).ok_or(failed(libc::ENODEV))?;
        if (radio_of(i) == Radio::On) == on {
            return Ok(());
        }
        if Instant::now() > end {
            return Err(failed(libc::EPERM));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nest(kind: u16, parts: &[Vec<u8>]) -> Vec<u8> {
        attribute(kind | 0x8000, &parts.concat())
    }

    fn message(kind: u16, body: &[u8]) -> Vec<u8> {
        let mut m = ((16 + body.len()) as u32).to_ne_bytes().to_vec();
        m.extend(kind.to_ne_bytes());
        m.extend([0; 10]);
        m.extend(body);
        m.resize(m.len().next_multiple_of(4), 0);
        m
    }

    fn access_point() -> Vec<u8> {
        [
            attribute(1, &[2, 0, 0, 0, 0, 7]),
            attribute(2, &5180u32.to_ne_bytes()),
            attribute(5, &0x0411u16.to_ne_bytes()),
            attribute(6, &[1, 1, 0x8c, 0, 4, b't', b'e', b's', b't', 45, 0]),
            attribute(7, &(-6150i32).to_ne_bytes()),
            attribute(9, &1u32.to_ne_bytes()),
            attribute(10, &1200u32.to_ne_bytes()),
        ]
        .concat()
    }

    #[test]
    fn reads_an_access_point() {
        let h = heard(&access_point()).unwrap();
        assert_eq!((h.bss.ssid.as_slice(), h.bss.bssid), (&b"test"[..], [2, 0, 0, 0, 0, 7]));
        assert_eq!((h.bss.rssi_dbm, h.bss.primary_khz), (-61, 5_180_000));
        assert!(h.bss.privacy && h.bss.connected);
        assert_eq!(h.age, Duration::from_millis(1200));
    }

    #[test]
    fn broken_data_never_panics() {
        let good = access_point();
        for end in 0..good.len() {
            let _ = heard(&good[..end]);
            let _ = read_packet(&message(30, &good)[..end], &mut Vec::new());
        }
        for i in 0..good.len() {
            for value in [0, 1, 3, 5, 0x7f, 0xff] {
                let mut bad = good.clone();
                bad[i] = value;
                let _ = heard(&bad);
                let _ = abilities(&[nest(ATTR_BANDS, &[bad.clone()])]);
                let _ = (interface(&bad), station_signal(&bad));
            }
        }
        assert_eq!(attributes(&[0, 0, 0, 0, 1]).count(), 0);
        assert_eq!(ssid(&[0, 9, b'a']), b"");
    }

    #[test]
    fn follows_an_exchange_to_its_end() {
        let mut answers = Vec::new();
        let part = [message(30, b"HEADone."), message(30, b"HEADtwo.")].concat();
        assert_eq!(read_packet(&part, &mut answers), Progress::More);
        assert_eq!(answers, [b"one.", b"two."]);
        let done = message(libc::NLMSG_DONE as u16, &0i32.to_ne_bytes());
        assert_eq!(read_packet(&done, &mut answers), Progress::Done);
        let denied = message(libc::NLMSG_ERROR as u16, &(-libc::EPERM).to_ne_bytes());
        assert_eq!(read_packet(&denied, &mut answers), Progress::Failed(libc::EPERM));
    }

    #[test]
    fn collects_abilities_from_pieces() {
        let channel = |off: bool| {
            nest(0, &[attribute(1, &[0; 4]), if off { attribute(2, &[]) } else { Vec::new() }])
        };
        let band = |id, parts: &[Vec<u8>]| nest(ATTR_BANDS, &[nest(id, parts)]);
        let old = [band(0, &[attribute(4, &[1, 0])]), band(1, &[attribute(8, &[0; 4])])];
        let found = abilities(&old);
        assert_eq!(found, Abilities { generation: Some(Generation::Wifi5), six: Some(false) });
        let six = |off| band(3, &[nest(1, &[channel(true), channel(off)])]);
        let he = band(1, &[nest(9, &[nest(0, &[attribute(2, &[0; 6])])])]);
        let found = abilities(&[he.clone(), six(false)]);
        assert_eq!(found, Abilities { generation: Some(Generation::Wifi6), six: Some(true) });
        // Present, but the region does not allow it.
        assert_eq!(abilities(&[he, six(true)]).six, None);
        assert_eq!(abilities(&[]), Abilities::default());
    }

    #[test]
    fn old_results_do_not_pass_for_a_scan() {
        let list = |ages: &[(u8, u64, bool)]| {
            let one = |(id, age, connected): &(u8, u64, bool)| {
                let mut h = heard(&access_point()).unwrap();
                h.bss.bssid[5] = *id;
                h.bss.connected = *connected;
                h.age = Duration::from_secs(*age);
                h
            };
            ages.iter().map(one).collect::<Vec<_>>()
        };
        let took = Some(Duration::from_secs(3));
        let (fresh, found) = newest(list(&[(1, 9, true), (2, 1, false), (3, 20, false)]), took);
        assert_eq!((fresh, found.len()), (true, 2));
        let (fresh, found) = newest(list(&[(1, 0, true), (3, 20, false)]), took);
        assert_eq!((fresh, found.len()), (false, 2));
        assert!(!newest(list(&[(2, 0, false)]), None).0);
    }

    #[test]
    fn switches_of_other_adapters_do_not_count() {
        let root = std::env::temp_dir().join(format!("wisak-rfkill-{}", std::process::id()));
        let switch = |n: u32, name: &str, kind: &str, soft: &str, hard: &str| {
            let dir = root.join(format!("rfkill{n}"));
            fs::create_dir_all(&dir).unwrap();
            for (file, text) in [("name", name), ("type", kind), ("soft", soft), ("hard", hard)] {
                fs::write(dir.join(file), format!("{text}\n")).unwrap();
            }
        };
        switch(0, "hci0", "bluetooth", "1", "1");
        switch(1, "phy0", "wlan", "0", "0");
        switch(2, "phy10", "wlan", "1", "0");
        assert_eq!((radio(&root, 0), radio(&root, 1)), (Radio::On, Radio::On));
        assert_eq!(radio(&root, 10), Radio::Off);
        switch(3, "laptop-wlan", "wlan", "0", "1");
        assert_eq!(radio(&root, 0), Radio::HardwareOff);
        fs::remove_dir_all(&root).unwrap();
        assert_eq!(radio(&root, 0), Radio::On);
    }
}
