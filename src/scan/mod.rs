//! Platform scan backends. Each returns the same platform-neutral records.

use std::fmt;

use crate::ie::Generation;

#[cfg(windows)]
mod device;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use self::{
    device::enable_device,
    windows::{presence, scan, set_radio, signal},
};

#[cfg(target_os = "linux")]
pub use self::linux::{presence, scan, set_radio, signal};
#[cfg(target_os = "macos")]
pub use self::macos::{
    Permission, permission, presence, request_location, scan, set_radio, signal,
};

/// One BSS (one radio of one access point, for one SSID).
#[derive(Debug, Clone)]
pub struct Bss {
    /// Raw SSID bytes; empty when hidden.
    pub ssid: Vec<u8>,
    pub bssid: [u8; 6],
    pub rssi_dbm: i32,
    /// Center of the 20 MHz primary channel.
    pub primary_khz: u32,
    pub privacy: bool,
    /// Information elements; may be empty where the system does not give them.
    pub ies: Vec<u8>,
    /// What the system itself says, used when `ies` is empty.
    pub summary: Option<Summary>,
    pub connected: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Summary {
    pub width: u32,
    pub generation: Generation,
    pub security: &'static str,
}

#[derive(Debug, Clone)]
pub struct Adapter {
    pub id: AdapterId,
    pub name: String,
    /// The driver reported that the requested scan finished. When false, the
    /// list may be older results.
    pub fresh: bool,
    /// Newest WiFi generation the adapter supports, when the system says.
    pub generation: Option<Generation>,
    pub result: Result<Vec<Bss>, ScanError>,
}

/// Stable identity of an adapter (the interface GUID on Windows).
pub type AdapterId = u128;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Radio {
    On,
    /// Turned off in software; `set_radio` can turn it on.
    Off,
    /// Turned off by a switch or key on the computer; software cannot change it.
    HardwareOff,
}

/// Turning one adapter off turns off all of them.
pub const SHARED_RADIO: bool = cfg!(target_os = "linux");

/// An adapter that is present and enabled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdapterStatus {
    pub id: AdapterId,
    pub name: String,
    pub generation: Option<Generation>,
    /// Whether it receives 6 GHz, when the system says so directly.
    pub six: Option<bool>,
    pub radio: Radio,
    pub connected: bool,
}

impl AdapterStatus {
    /// False only means "not known".
    pub fn cannot_see_6ghz(&self) -> bool {
        self.six.map_or_else(|| cannot_see_6ghz(self.generation), |six| !six)
    }
}

/// The adapter is older than WiFi 6, so it cannot receive 6 GHz. False only
/// means "not known": not every WiFi 6 or 7 adapter has 6 GHz, and Windows does
/// not list an adapter's bands.
pub fn cannot_see_6ghz(generation: Option<Generation>) -> bool {
    generation.is_some_and(|g| g < Generation::Wifi6)
}

/// An adapter that is present but disabled as a device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisabledAdapter {
    pub name: String,
    /// Device instance ID, for `enable_device`.
    pub instance: String,
}

/// What WiFi hardware there is right now. Cheap to read, unlike a scan.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Presence {
    pub adapters: Vec<AdapterStatus>,
    pub disabled: Vec<DisabledAdapter>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EnableError {
    /// The user answered No in the User Account Control prompt.
    Cancelled,
    Failed(u32),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScanError {
    /// Windows refuses scan results without location consent.
    LocationDenied,
    /// The service that runs WiFi does not answer: WLAN AutoConfig on Windows,
    /// NetworkManager on Linux.
    ServiceStopped,
    /// WiFi is switched off.
    RadioOff,
    Unsupported,
    Os(i64),
}

impl fmt::Display for ScanError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ScanError::LocationDenied if cfg!(target_os = "macos") => {
                write!(f, "access denied: only the app, with Location Services allowed, can scan")
            }
            ScanError::LocationDenied => write!(
                f,
                "access denied: turn on Location services and \"Let desktop apps access your \
                 location\" in Settings > Privacy & security > Location (ms-settings:privacy-location)"
            ),
            ScanError::ServiceStopped if cfg!(target_os = "linux") => {
                write!(f, "no scan results, and NetworkManager (nmcli) did not start a scan")
            }
            ScanError::ServiceStopped => write!(f, "the WLAN AutoConfig service is not running"),
            ScanError::RadioOff => write!(f, "WiFi is turned off"),
            ScanError::Unsupported => write!(f, "scanning is not supported on this platform yet"),
            ScanError::Os(code) => write!(f, "system error {code}"),
        }
    }
}

impl std::error::Error for ScanError {}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
pub fn scan(_request: bool, _only: Option<AdapterId>) -> Result<Vec<Adapter>, ScanError> {
    Err(ScanError::Unsupported)
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
pub fn presence() -> Result<Presence, ScanError> {
    Err(ScanError::Unsupported)
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
pub fn signal(_id: AdapterId) -> Option<i32> {
    None
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
pub fn set_radio(_id: AdapterId, _on: bool) -> Result<(), ScanError> {
    Err(ScanError::Unsupported)
}

#[cfg(not(windows))]
pub fn enable_device(_instance: &str) -> Result<(), EnableError> {
    Err(EnableError::Failed(0))
}
