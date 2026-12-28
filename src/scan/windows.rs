//! Native WiFi API backend: scans, lists and, only through `set_radio`, turns
//! WiFi on or off. It never connects or disconnects a network.

use std::ffi::c_void;
use std::ptr::null_mut;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_NDIS_DOT11_POWER_STATE_INVALID, ERROR_SERVICE_NOT_ACTIVE, HANDLE,
};
use windows::Win32::NetworkManagement::WiFi::*;
use windows::core::GUID;

use crate::ie::Generation;

use super::{Adapter, AdapterId, AdapterStatus, Bss, Presence, Radio, ScanError, device};

/// Certified drivers finish within 4 seconds; allow a little more.
const SCAN_TIMEOUT: Duration = Duration::from_secs(6);

fn check(code: u32) -> Result<(), ScanError> {
    match code {
        0 => Ok(()),
        c if c == ERROR_ACCESS_DENIED.0 => Err(ScanError::LocationDenied),
        c if c == ERROR_SERVICE_NOT_ACTIVE.0 => Err(ScanError::ServiceStopped),
        c if c == ERROR_NDIS_DOT11_POWER_STATE_INVALID.0 => Err(ScanError::RadioOff),
        c => Err(ScanError::Os(c.into())),
    }
}

/// Memory returned by the WLAN API.
struct WlanBox<T>(*mut T);

impl<T> Drop for WlanBox<T> {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { WlanFreeMemory(self.0.cast()) };
        }
    }
}

struct Event {
    adapter: GUID,
    code: u32,
}

struct Interface {
    guid: GUID,
    name: String,
    connected: bool,
}

struct Client {
    handle: HANDLE,
    events: Receiver<Event>,
    /// Owned by the callback; freed after the handle is closed.
    sender: *mut Sender<Event>,
}

unsafe extern "system" fn on_event(data: *mut L2_NOTIFICATION_DATA, context: *mut c_void) {
    if data.is_null() || context.is_null() {
        return;
    }
    let (data, sender) = unsafe { (&*data, &*context.cast::<Sender<Event>>()) };
    let _ = sender.send(Event { adapter: data.InterfaceGuid, code: data.NotificationCode });
}

impl Client {
    fn open() -> Result<Client, ScanError> {
        let (mut version, mut handle) = (0, HANDLE::default());
        check(unsafe { WlanOpenHandle(2, None, &mut version, &mut handle) })?;
        let (tx, events) = channel();
        let client = Client { handle, events, sender: Box::into_raw(Box::new(tx)) };
        check(unsafe {
            WlanRegisterNotification(
                handle,
                WLAN_NOTIFICATION_SOURCE_ACM,
                false,
                Some(on_event),
                Some(client.sender.cast()),
                None,
                None,
            )
        })?;
        Ok(client)
    }

    fn adapters(&self) -> Result<Vec<Interface>, ScanError> {
        let mut list = WlanBox(null_mut());
        check(unsafe { WlanEnumInterfaces(self.handle, None, &mut list.0) })?;
        let infos = unsafe {
            let count = (*list.0).dwNumberOfItems as usize;
            std::slice::from_raw_parts((&raw const (*list.0).InterfaceInfo).cast(), count)
        };
        Ok(infos
            .iter()
            .map(|i: &WLAN_INTERFACE_INFO| {
                let name = &i.strInterfaceDescription;
                let end = name.iter().position(|c| *c == 0).unwrap_or(name.len());
                Interface {
                    guid: i.InterfaceGuid,
                    name: String::from_utf16_lossy(&name[..end]),
                    connected: i.isState == wlan_interface_state_connected,
                }
            })
            .collect())
    }

    /// Radio state of every PHY (roughly: every band) of an adapter.
    fn phys(&self, adapter: &GUID) -> Result<Vec<WLAN_PHY_RADIO_STATE>, ScanError> {
        let (mut size, mut data) = (0, WlanBox::<c_void>(null_mut()));
        check(unsafe {
            WlanQueryInterface(
                self.handle,
                adapter,
                wlan_intf_opcode_radio_state,
                None,
                &mut size,
                &mut data.0,
                None,
            )
        })?;
        if data.0.is_null() || (size as usize) < size_of::<WLAN_RADIO_STATE>() {
            return Ok(Vec::new());
        }
        let state = unsafe { &*data.0.cast::<WLAN_RADIO_STATE>() };
        Ok(state.PhyRadioState[..(state.dwNumberOfPhys as usize).min(64)].to_vec())
    }

    /// Ask for a scan and wait for the driver. `false`: it failed or timed out.
    fn refresh(&self, adapter: &GUID) -> Result<bool, ScanError> {
        check(unsafe { WlanScan(self.handle, adapter, None, None, None) })?;
        let end = Instant::now() + SCAN_TIMEOUT;
        while let Ok(e) = self.events.recv_timeout(end.saturating_duration_since(Instant::now())) {
            if e.adapter != *adapter {
                continue;
            }
            if e.code == wlan_notification_acm_scan_complete.0 as u32 {
                return Ok(true);
            }
            if e.code == wlan_notification_acm_scan_fail.0 as u32 {
                return Ok(false);
            }
        }
        Ok(false)
    }

    /// Newest generation among the PHY types the adapter lists.
    fn generation(&self, adapter: &GUID) -> Option<Generation> {
        let mut cap = WlanBox(null_mut());
        let code = unsafe { WlanGetInterfaceCapability(self.handle, adapter, None, &mut cap.0) };
        if code != 0 || cap.0.is_null() {
            return None;
        }
        let cap = unsafe { &*cap.0 };
        let types = &cap.dot11PhyTypes[..(cap.dwNumberOfSupportedPhys as usize).min(64)];
        generation(types)
    }

    fn connected(&self, adapter: &GUID) -> Option<[u8; 6]> {
        let (mut size, mut data) = (0, WlanBox::<c_void>(null_mut()));
        let code = unsafe {
            WlanQueryInterface(
                self.handle,
                adapter,
                wlan_intf_opcode_current_connection,
                None,
                &mut size,
                &mut data.0,
                None,
            )
        };
        if code != 0 || (size as usize) < size_of::<WLAN_CONNECTION_ATTRIBUTES>() {
            return None;
        }
        let c = unsafe { &*data.0.cast::<WLAN_CONNECTION_ATTRIBUTES>() };
        (c.isState == wlan_interface_state_connected)
            .then_some(c.wlanAssociationAttributes.dot11Bssid)
    }

    fn bss_list(&self, adapter: &GUID) -> Result<Vec<Bss>, ScanError> {
        let mut list = WlanBox(null_mut());
        check(unsafe {
            WlanGetNetworkBssList(
                self.handle,
                adapter,
                None,
                dot11_BSS_type_any,
                false,
                None,
                &mut list.0,
            )
        })?;
        let connected = self.connected(adapter);
        let base = list.0.cast::<u8>().cast_const();
        let (total, count, first) = unsafe {
            let l = &raw const *list.0;
            let first = (&raw const (*l).wlanBssEntries).cast::<WLAN_BSS_ENTRY>();
            ((*l).dwTotalSize as usize, (*l).dwNumberOfItems as usize, first)
        };
        let start = first as usize - base as usize;
        let size = size_of::<WLAN_BSS_ENTRY>();
        let fits = total.saturating_sub(start) / size;
        let bss = (0..count.min(fits)).map(|i| {
            let e = unsafe { &*first.add(i) };
            // IE offsets count from the entry; keep them inside the list.
            let from = start + i * size + e.ulIeOffset as usize;
            let len = e.ulIeSize as usize;
            let ies = if from + len <= total {
                unsafe { std::slice::from_raw_parts(base.add(from), len) }.to_vec()
            } else {
                Vec::new()
            };
            let ssid = &e.dot11Ssid;
            Bss {
                ssid: ssid.ucSSID[..(ssid.uSSIDLength as usize).min(32)].to_vec(),
                bssid: e.dot11Bssid,
                rssi_dbm: e.lRssi,
                primary_khz: e.ulChCenterFrequency,
                privacy: e.usCapabilityInformation & 0x10 != 0,
                ies,
                summary: None,
                connected: connected == Some(e.dot11Bssid),
            }
        });
        Ok(bss.collect())
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        unsafe {
            // Unregistering waits for running callbacks, so the sender can go.
            WlanRegisterNotification(
                self.handle,
                WLAN_NOTIFICATION_SOURCE_NONE,
                false,
                None,
                None,
                None,
                None,
            );
            WlanCloseHandle(self.handle, None);
            drop(Box::from_raw(self.sender));
        }
    }
}

/// Scan with one adapter, or with every one in turn. `request` false lists what
/// Windows already knows.
pub fn scan(request: bool, only: Option<AdapterId>) -> Result<Vec<Adapter>, ScanError> {
    let client = Client::open()?;
    Ok(client
        .adapters()?
        .into_iter()
        .filter(|i| only.is_none_or(|id| id == i.guid.to_u128()))
        .map(|Interface { guid, name, .. }| {
            let refreshed = if request { client.refresh(&guid) } else { Ok(false) };
            let fresh = refreshed == Ok(true);
            // A refused scan still allows listing cached results, except without consent.
            let result = match refreshed {
                Err(e @ (ScanError::LocationDenied | ScanError::RadioOff)) => Err(e),
                _ => client.bss_list(&guid),
            };
            let generation = client.generation(&guid);
            Adapter { id: guid.to_u128(), generation, name, fresh, result }
        })
        .collect())
}

fn generation(types: &[DOT11_PHY_TYPE]) -> Option<Generation> {
    let one = |t: &DOT11_PHY_TYPE| match t.0 {
        2 | 4..=6 => Some(Generation::Legacy),
        7 => Some(Generation::Wifi4),
        8 => Some(Generation::Wifi5),
        10 => Some(Generation::Wifi6),
        11 => Some(Generation::Wifi7),
        _ => None,
    };
    types.iter().filter_map(one).max()
}

/// A PHY works only when neither its software nor hardware state is off.
fn radio(phys: &[WLAN_PHY_RADIO_STATE]) -> Radio {
    let hardware_off =
        |p: &WLAN_PHY_RADIO_STATE| p.dot11HardwareRadioState == dot11_radio_state_off;
    let software_off =
        |p: &WLAN_PHY_RADIO_STATE| p.dot11SoftwareRadioState == dot11_radio_state_off;
    if phys.is_empty() || phys.iter().any(|p| !hardware_off(p) && !software_off(p)) {
        Radio::On
    } else if phys.iter().all(hardware_off) {
        Radio::HardwareOff
    } else {
        Radio::Off
    }
}

pub fn presence() -> Result<Presence, ScanError> {
    let client = Client::open()?;
    let adapters = client.adapters()?.into_iter().map(|i| AdapterStatus {
        id: i.guid.to_u128(),
        // Unreadable: assume on, and let the scan report what is wrong.
        radio: client.phys(&i.guid).map_or(Radio::On, |p| radio(&p)),
        generation: client.generation(&i.guid),
        // Windows does not list an adapter's bands.
        six: None,
        name: i.name,
        connected: i.connected,
    });
    Ok(Presence { adapters: adapters.collect(), disabled: device::disabled() })
}

/// Signal of the current connection in dBm, without a scan.
pub fn signal(id: AdapterId) -> Option<i32> {
    let client = Client::open().ok()?;
    let (mut size, mut data) = (0, WlanBox::<c_void>(null_mut()));
    let code = unsafe {
        WlanQueryInterface(
            client.handle,
            &GUID::from_u128(id),
            wlan_intf_opcode_rssi,
            None,
            &mut size,
            &mut data.0,
            None,
        )
    };
    if code != 0 || data.0.is_null() || (size as usize) < size_of::<i32>() {
        return None;
    }
    // The documentation does not give the unit, so accept only plausible dBm.
    let dbm = unsafe { data.0.cast::<i32>().read_unaligned() };
    (-120..0).contains(&dbm).then_some(dbm)
}

/// Turn WiFi on or off, like the switch in Windows. Needs no administrator.
pub fn set_radio(id: AdapterId, on: bool) -> Result<(), ScanError> {
    let client = Client::open()?;
    let guid = GUID::from_u128(id);
    let state = if on { dot11_radio_state_on } else { dot11_radio_state_off };
    for phy in client.phys(&guid)? {
        let new = WLAN_PHY_RADIO_STATE { dot11SoftwareRadioState: state, ..phy };
        let result = check(unsafe {
            WlanSetInterface(
                client.handle,
                &guid,
                wlan_intf_opcode_radio_state,
                size_of::<WLAN_PHY_RADIO_STATE>() as u32,
                (&raw const new).cast(),
                None,
            )
        });
        // Here "access denied" is about the switch, not about location.
        result.map_err(|e| match e {
            ScanError::LocationDenied => ScanError::Os(ERROR_ACCESS_DENIED.0.into()),
            e => e,
        })?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn radio_state_of_all_phys() {
        let phy = |software, hardware| WLAN_PHY_RADIO_STATE {
            dwPhyIndex: 0,
            dot11SoftwareRadioState: software,
            dot11HardwareRadioState: hardware,
        };
        let (on, off) = (dot11_radio_state_on, dot11_radio_state_off);
        assert_eq!(radio(&[phy(on, on), phy(off, on)]), Radio::On);
        assert_eq!(radio(&[phy(off, on), phy(off, on)]), Radio::Off);
        assert_eq!(radio(&[phy(on, off), phy(off, off)]), Radio::HardwareOff);
        assert_eq!(radio(&[]), Radio::On);
    }

    #[test]
    fn newest_generation_wins() {
        let types = |list: &[i32]| list.iter().map(|t| DOT11_PHY_TYPE(*t)).collect::<Vec<_>>();
        assert_eq!(generation(&types(&[4, 5, 6, 7, 8])), Some(Generation::Wifi5));
        assert_eq!(generation(&types(&[7, 11, 10])), Some(Generation::Wifi7));
        assert_eq!(generation(&types(&[0])), None);
    }

    /// Reads the real machine; also fine without any WiFi adapter.
    #[test]
    fn presence_never_panics() {
        println!("{:?}", presence());
    }
}
