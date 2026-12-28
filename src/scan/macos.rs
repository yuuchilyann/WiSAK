//! CoreWLAN backend. Network names and addresses need location permission, which
//! macOS gives only to an app bundle. It never connects or disconnects.

use std::cell::RefCell;

use objc2::rc::{Retained, autoreleasepool};
use objc2_core_location::{CLAuthorizationStatus, CLLocationManager};
use objc2_core_wlan::{
    CWChannel, CWChannelBand, CWChannelWidth, CWInterface, CWNetwork, CWPHYMode, CWSecurity,
    CWWiFiClient,
};
use objc2_foundation::{NSBundle, NSData, NSSet};

use crate::channel::Band;
use crate::ie::Generation;

use super::{Adapter, AdapterId, AdapterStatus, Bss, Presence, Radio, ScanError, Summary};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Permission {
    /// Started outside an app bundle, so macOS never asks the user.
    NotAnApp,
    NotAsked,
    Denied,
    Allowed,
}

pub fn permission() -> Permission {
    // The replacement needs an instance on the main thread; this works anywhere.
    #[allow(deprecated)]
    let status = unsafe { CLLocationManager::authorizationStatus_class() };
    match status {
        CLAuthorizationStatus::AuthorizedAlways | CLAuthorizationStatus::AuthorizedWhenInUse => {
            Permission::Allowed
        }
        _ if NSBundle::mainBundle().bundleIdentifier().is_none() => Permission::NotAnApp,
        CLAuthorizationStatus::NotDetermined => Permission::NotAsked,
        _ => Permission::Denied,
    }
}

/// Show the system's question. Call on the main thread.
pub fn request_location() {
    thread_local! {
        // The question disappears when its manager is released.
        static MANAGER: RefCell<Option<Retained<CLLocationManager>>> = const { RefCell::new(None) };
    }
    MANAGER.with_borrow_mut(|m| {
        let manager = m.get_or_insert_with(|| unsafe { CLLocationManager::new() });
        unsafe { manager.requestWhenInUseAuthorization() };
    });
}

fn interfaces() -> Vec<(String, Retained<CWInterface>)> {
    let list = unsafe { CWWiFiClient::sharedWiFiClient().interfaces() };
    let list = list.map(|l| l.to_vec()).unwrap_or_default();
    list.into_iter().filter_map(|i| Some((unsafe { i.interfaceName() }?.to_string(), i))).collect()
}

/// The interface name ("en0") as a number; it is what macOS identifies it by.
fn id(name: &str) -> AdapterId {
    name.bytes().fold(0, |id, b| (id << 8) | AdapterId::from(b))
}

fn find(wanted: AdapterId) -> Option<Retained<CWInterface>> {
    interfaces().into_iter().find(|(name, _)| id(name) == wanted).map(|(_, i)| i)
}

fn label(name: &str) -> String {
    format!("Wi-Fi ({name})")
}

/// 0 means there is no connection.
fn rssi(i: &CWInterface) -> Option<i32> {
    i32::try_from(unsafe { i.rssiValue() }).ok().filter(|dbm| (-120..0).contains(dbm))
}

fn sees_6ghz(i: &CWInterface) -> Option<bool> {
    let channels = unsafe { i.supportedWLANChannels() }?;
    let six = |c: Retained<CWChannel>| unsafe { c.channelBand() } == CWChannelBand::Band6GHz;
    (channels.count() > 0).then(|| channels.allObjects().to_vec().into_iter().any(six))
}

pub fn presence() -> Result<Presence, ScanError> {
    autoreleasepool(|_| {
        let adapters = interfaces().into_iter().map(|(name, i)| {
            let on = unsafe { i.powerOn() };
            AdapterStatus {
                id: id(&name),
                name: label(&name),
                // macOS tells only the generation of the current connection.
                generation: None,
                six: sees_6ghz(&i),
                radio: if on { Radio::On } else { Radio::Off },
                connected: on && rssi(&i).is_some(),
            }
        });
        Ok(Presence { adapters: adapters.collect(), disabled: Vec::new() })
    })
}

/// Scan with one adapter, or with every one in turn. `request` false lists what
/// macOS already knows.
pub fn scan(request: bool, only: Option<AdapterId>) -> Result<Vec<Adapter>, ScanError> {
    autoreleasepool(|_| {
        let chosen = interfaces().into_iter().filter(|(n, _)| only.is_none_or(|o| o == id(n)));
        Ok(chosen
            .map(|(name, i)| {
                let (fresh, result) = scan_one(&i, request);
                Adapter { id: id(&name), name: label(&name), fresh, generation: None, result }
            })
            .collect())
    })
}

fn scan_one(i: &CWInterface, request: bool) -> (bool, Result<Vec<Bss>, ScanError>) {
    if !unsafe { i.powerOn() } {
        return (false, Err(ScanError::RadioOff));
    }
    let known = || unsafe { i.cachedScanResults() }.filter(|l| l.count() > 0);
    let (fresh, list) = if request {
        match unsafe { i.scanForNetworksWithName_includeHidden_error(None, true) } {
            Ok(list) => (true, Some(list)),
            // Often just busy; the last results are better than nothing.
            Err(e) => match known() {
                Some(list) => (false, Some(list)),
                None => return (false, Err(ScanError::Os(e.code() as i64))),
            },
        }
    } else {
        (false, known())
    };
    (fresh, networks(i, list.as_deref()))
}

fn networks(i: &CWInterface, list: Option<&NSSet<CWNetwork>>) -> Result<Vec<Bss>, ScanError> {
    let connected = unsafe { i.bssid() }.and_then(|b| address(&b.to_string()));
    let all = list.map(|l| l.allObjects().to_vec()).unwrap_or_default();
    let found: Vec<Bss> = all.iter().filter_map(|n| bss(n, connected)).collect();
    // Without permission macOS still lists networks, but leaves out who they are.
    if found.is_empty() && (!all.is_empty() || permission() != Permission::Allowed) {
        return Err(ScanError::LocationDenied);
    }
    Ok(found)
}

fn bss(n: &CWNetwork, connected: Option<[u8; 6]>) -> Option<Bss> {
    let bssid = address(&unsafe { n.bssid() }?.to_string())?;
    let channel = unsafe { n.wlanChannel() }?;
    let band = match unsafe { channel.channelBand() } {
        CWChannelBand::Band2GHz => Band::Ghz2,
        CWChannelBand::Band5GHz => Band::Ghz5,
        CWChannelBand::Band6GHz => Band::Ghz6,
        _ => return None,
    };
    let number = u8::try_from(unsafe { channel.channelNumber() }).ok()?;
    let bytes = |d: Option<Retained<NSData>>| d.map(|d| d.to_vec()).unwrap_or_default();
    Some(Bss {
        ssid: bytes(unsafe { n.ssidData() }),
        bssid,
        rssi_dbm: i32::try_from(unsafe { n.rssiValue() }).ok()?,
        primary_khz: band.mhz(number) * 1000,
        privacy: !unsafe { n.supportsSecurity(CWSecurity::None) },
        ies: bytes(unsafe { n.informationElementData() }),
        summary: Some(Summary {
            width: width(unsafe { channel.channelWidth() }),
            generation: generation(n),
            security: security(n),
        }),
        connected: connected == Some(bssid),
    })
}

/// 0 when macOS does not say; the network is then drawn 20 MHz wide and marked.
fn width(w: CWChannelWidth) -> u32 {
    match w {
        CWChannelWidth::Width20MHz => 20,
        CWChannelWidth::Width40MHz => 40,
        CWChannelWidth::Width80MHz => 80,
        CWChannelWidth::Width160MHz => 160,
        _ => 0,
    }
}

fn generation(n: &CWNetwork) -> Generation {
    // kCWPHYMode11be, which the bindings do not name yet.
    const MODE_11BE: CWPHYMode = CWPHYMode(7);
    let has = |mode| unsafe { n.supportsPHYMode(mode) };
    match () {
        _ if has(MODE_11BE) => Generation::Wifi7,
        _ if has(CWPHYMode::Mode11ax) => Generation::Wifi6,
        _ if has(CWPHYMode::Mode11ac) => Generation::Wifi5,
        _ if has(CWPHYMode::Mode11n) => Generation::Wifi4,
        _ => Generation::Legacy,
    }
}

/// The same words as `ie::Info::security`.
fn security(n: &CWNetwork) -> &'static str {
    let has = |s| unsafe { n.supportsSecurity(s) };
    match () {
        _ if has(CWSecurity::WPA3Transition) => "WPA2/WPA3",
        _ if has(CWSecurity::WPA3Personal) => "WPA3",
        _ if has(CWSecurity::WPAPersonalMixed) => "WPA/WPA2",
        _ if has(CWSecurity::WPA2Personal) => "WPA2",
        _ if has(CWSecurity::WPAPersonal) => "WPA",
        _ if has(CWSecurity::OWE) || has(CWSecurity::OWETransition) => "OWE",
        _ if has(CWSecurity::WPA3Enterprise)
            || has(CWSecurity::WPA2Enterprise)
            || has(CWSecurity::WPAEnterpriseMixed)
            || has(CWSecurity::WPAEnterprise) =>
        {
            "Enterprise"
        }
        _ if has(CWSecurity::WEP) || has(CWSecurity::DynamicWEP) => "WEP",
        _ if has(CWSecurity::None) => "Open",
        _ => "?",
    }
}

/// "a:1b:2:3:4:5"; macOS may leave out leading zeros.
fn address(text: &str) -> Option<[u8; 6]> {
    let bytes: Option<Vec<u8>> = text.split(':').map(|b| u8::from_str_radix(b, 16).ok()).collect();
    bytes?.try_into().ok()
}

/// Signal of the current connection in dBm, without a scan.
pub fn signal(id: AdapterId) -> Option<i32> {
    autoreleasepool(|_| rssi(&*find(id)?))
}

/// Turn WiFi on or off, like the switch in the menu bar.
pub fn set_radio(id: AdapterId, on: bool) -> Result<(), ScanError> {
    autoreleasepool(|_| {
        let interface = find(id).ok_or(ScanError::Unsupported)?;
        unsafe { interface.setPower_error(on) }.map_err(|e| ScanError::Os(e.code() as i64))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_and_ids() {
        assert_eq!(address("2:0:5e:10:0:ff"), Some([2, 0, 0x5e, 0x10, 0, 0xff]));
        assert_eq!(address("2:0:5e"), None);
        assert_eq!(address("x:0:5e:10:0:ff"), None);
        assert_ne!(id("en0"), id("en1"));
    }

    /// Reads the real machine; also fine without WiFi or permission.
    #[test]
    fn reading_never_panics() {
        println!("{:?} {:?}", permission(), presence());
        println!("{:?}", scan(false, None).map(|a| a.len()));
    }
}
