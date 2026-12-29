//! Made-up scan results for `--demo`. The BSSIDs are locally administered
//! (02:…), so they belong to no real device.

use crate::ie::Generation;
use crate::scan::{Adapter, AdapterId, AdapterStatus, Bss, DisabledAdapter, Presence, Radio};

const USB: AdapterId = 2;

fn status(id: AdapterId, name: &str, generation: Generation, radio: Radio) -> AdapterStatus {
    let connected = radio == Radio::On && id != USB;
    AdapterStatus {
        id,
        name: name.into(),
        generation: Some(generation),
        six: None,
        radio,
        connected,
    }
}

pub fn built_in(radio: Radio) -> AdapterStatus {
    status(1, "Demo adapter", Generation::Wifi5, radio)
}

/// Pretended hardware: `--demo`, or `--demo=off`, `switch`, `disabled`,
/// `none`, `two`, `mixed` (one usable, one disabled).
pub fn presence(kind: &str) -> Presence {
    let off = DisabledAdapter { name: "Demo adapter".into(), instance: "demo".into() };
    let usb = status(USB, "Demo USB adapter", Generation::Wifi7, Radio::On);
    let (adapters, disabled) = match kind {
        "off" => (vec![built_in(Radio::Off)], vec![]),
        "switch" => (vec![built_in(Radio::HardwareOff)], vec![]),
        "disabled" => (vec![], vec![off]),
        "none" => (vec![], vec![]),
        "two" => (vec![built_in(Radio::On), usb], vec![]),
        "mixed" => (vec![usb], vec![off]),
        _ => (vec![built_in(Radio::On)], vec![]),
    };
    Presence { adapters, disabled }
}

fn ie(id: u8, body: &[u8]) -> Vec<u8> {
    [&[id, body.len() as u8], body].concat()
}

pub fn scan(id: AdapterId) -> Vec<Adapter> {
    let ht = ie(45, &[]);
    let vht = |seg0| [ie(45, &[]), ie(191, &[]), ie(192, &[1, seg0, 0, 0, 0])].concat();
    let wpa2 = ie(48, &[1, 0, 0, 15, 172, 4, 1, 0, 0, 15, 172, 4, 1, 0, 0, 15, 172, 2]);
    let wpa3 = ie(48, &[1, 0, 0, 15, 172, 4, 1, 0, 0, 15, 172, 4, 1, 0, 0, 15, 172, 8]);
    let load = |u| ie(11, &[4, 0, u, 0, 0]);
    let he = ie(255, &[35]);
    let text = |id, s: &str| [&[0x10, id, 0, s.len() as u8], s.as_bytes()].concat();
    let wps = |model| {
        let maker = text(0x21, "Example Networks");
        ie(221, &[&[0, 0x50, 0xf2, 4], &maker[..], &text(0x23, model)].concat())
    };
    // Name, last two address bytes (device, network), MHz, dBm, elements.
    let mut list = vec![
        ("Home", [1, 0], 2427, -46, [&ht[..], &wpa2, &load(48), &wps("EX-100")].concat()),
        ("Home-Guest", [1, 1], 2427, -47, [&ht[..], &wpa2, &load(48)].concat()),
        ("Neighbor A", [2, 0], 2412, -64, [&ht[..], &wpa2].concat()),
        (
            "Office",
            [3, 0],
            2457,
            -55,
            [&ht[..], &ie(61, &[10, 7, 0, 0, 0]), &wpa2, &load(90)].concat(),
        ),
        ("Cafe Free WiFi", [4, 0], 2462, -78, ht.clone()),
        ("", [5, 0x3c], 2462, -82, [&ht[..], &wpa3].concat()),
        ("", [1, 2], 2427, -48, [&ht[..], &wpa2, &load(48)].concat()),
        ("", [10, 0x7e], 2437, -71, [&ht[..], &wpa2, &wps("EX-20 Camera")].concat()),
        ("Home-5G", [1, 4], 5745, -42, [&vht(155)[..], &wpa2, &load(26)].concat()),
        ("Office-5G", [3, 4], 5785, -48, [&vht(155)[..], &wpa2].concat()),
        ("鄰居的網路", [6, 0], 5805, -69, [&vht(155)[..], &he, &wpa3, &load(36)].concat()),
        ("Neighbor B", [7, 0], 5765, -79, [&ht[..], &he, &wpa2, &load(51)].concat()),
        ("Meeting room", [8, 0], 5260, -74, [&vht(58)[..], &wpa2].concat()),
        ("Studio", [9, 0], 5500, -81, [&vht(106)[..], &wpa2].concat()),
    ];
    let six = |ch| ie(255, &[36, 0, 0, 2, 0, 0, 0, ch, 2, 39, 0, 0]);
    if id == USB {
        // Other antennas hear the same networks a little differently.
        list.iter_mut().for_each(|n| n.3 += 3);
        list.push(("Home-6G", [1, 8], 6135, -51, [&he[..], &six(37), &wpa3].concat()));
        list.push(("Studio-6G", [9, 8], 6155, -72, [&he[..], &six(41), &wpa3].concat()));
    }
    let result = list.into_iter().map(|(name, [device, n], mhz, rssi, ies)| Bss {
        ssid: name.as_bytes().to_vec(),
        bssid: [2, 0, 0x5e, 0, device, n],
        rssi_dbm: rssi,
        primary_khz: mhz * 1000,
        privacy: name != "Cafe Free WiFi",
        ies,
        summary: None,
        connected: id != USB && name == "Home-5G",
    });
    vec![Adapter {
        id,
        name: "Demo adapter".into(),
        generation: None,
        fresh: true,
        result: Ok(result.collect()),
    }]
}

/// Signal of the pretended connection: nearly still, with ten seconds of
/// "movement" every 90 seconds.
pub fn signal() -> i32 {
    use std::hash::{BuildHasher, RandomState};
    let time = std::time::UNIX_EPOCH.elapsed().unwrap_or_default().as_secs();
    let random = RandomState::new().hash_one(time);
    let wave = if time % 90 < 10 { 5 } else { 1 };
    -42 - (random % (wave + 1)) as i32
}
