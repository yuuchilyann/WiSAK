//! WiFi adapters disabled as devices, which the WLAN API does not list, and
//! enabling one again after the user asked for it.

use windows::Win32::Devices::DeviceAndDriverInstallation::*;
use windows::Win32::Foundation::{CloseHandle, ERROR_CANCELLED, WAIT_OBJECT_0};
use windows::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
};
use windows::Win32::System::Registry::{
    KEY_READ, REG_DWORD, RRF_RT_REG_DWORD, RegCloseKey, RegGetValueW,
};
use windows::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject};
use windows::Win32::UI::Shell::{
    SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;
use windows::core::{HSTRING, PCWSTR, w};

use super::{DisabledAdapter, EnableError};

/// `*IfType` of 802.11 adapters (IF_TYPE_IEEE80211).
const WIFI: u32 = 71;
const ENABLE_TIMEOUT_MS: u32 = 30_000;

struct Devices(HDEVINFO);

impl Drop for Devices {
    fn drop(&mut self) {
        let _ = unsafe { SetupDiDestroyDeviceInfoList(self.0) };
    }
}

/// Hardware, as opposed to WiFi Direct and other virtual adapters.
fn physical(instance: &str) -> bool {
    !["{", "ROOT\\", "SWD\\"].iter().any(|p| instance.to_ascii_uppercase().starts_with(p))
}

fn text(raw: &[u16]) -> String {
    let end = raw.iter().position(|c| *c == 0).unwrap_or(raw.len());
    String::from_utf16_lossy(&raw[..end])
}

/// Present but disabled WiFi adapters. Reads only; needs no administrator.
pub fn disabled() -> Vec<DisabledAdapter> {
    let class = Some(&GUID_DEVCLASS_NET as *const _);
    let Ok(list) = (unsafe { SetupDiGetClassDevsW(class, None, None, DIGCF_PRESENT) }) else {
        return Vec::new();
    };
    let list = Devices(list);
    let mut found = Vec::new();
    for index in 0.. {
        let mut dev =
            SP_DEVINFO_DATA { cbSize: size_of::<SP_DEVINFO_DATA>() as u32, ..Default::default() };
        if unsafe { SetupDiEnumDeviceInfo(list.0, index, &mut dev) }.is_err() {
            break;
        }
        let (mut status, mut problem) = (CM_DEVNODE_STATUS_FLAGS(0), CM_PROB(0));
        let code = unsafe { CM_Get_DevNode_Status(&mut status, &mut problem, dev.DevInst, 0) };
        if code != CR_SUCCESS || problem != CM_PROB_DISABLED || !is_wifi(&list, &dev) {
            continue;
        }
        let mut id = [0u16; 256];
        if unsafe { SetupDiGetDeviceInstanceIdW(list.0, &dev, Some(&mut id), None) }.is_err() {
            continue;
        }
        let instance = text(&id);
        if physical(&instance) {
            let name = name(&list, &dev).unwrap_or_else(|| instance.clone());
            found.push(DisabledAdapter { name, instance });
        }
    }
    found
}

fn is_wifi(list: &Devices, dev: &SP_DEVINFO_DATA) -> bool {
    let global = DICS_FLAG_GLOBAL.0;
    let key = unsafe { SetupDiOpenDevRegKey(list.0, dev, global, 0, DIREG_DRV, KEY_READ.0) };
    let Ok(key) = key else { return false };
    let (mut value, mut size, mut kind) = (0u32, 4u32, REG_DWORD);
    let code = unsafe {
        RegGetValueW(
            key,
            None,
            w!("*IfType"),
            RRF_RT_REG_DWORD,
            Some(&mut kind),
            Some((&raw mut value).cast()),
            Some(&mut size),
        )
    };
    let _ = unsafe { RegCloseKey(key) };
    code.is_ok() && value == WIFI
}

fn name(list: &Devices, dev: &SP_DEVINFO_DATA) -> Option<String> {
    [SPDRP_FRIENDLYNAME, SPDRP_DEVICEDESC].into_iter().find_map(|property| {
        let mut raw = [0u8; 512];
        unsafe {
            SetupDiGetDeviceRegistryPropertyW(list.0, dev, property, None, Some(&mut raw), None)
        }
        .ok()?;
        let wide: Vec<u16> =
            raw.as_chunks::<2>().0.iter().map(|b| u16::from_le_bytes(*b)).collect();
        Some(text(&wide)).filter(|s| !s.is_empty())
    })
}

/// Enable a disabled adapter with Windows' own `pnputil`, which shows the User
/// Account Control prompt; WiSAK itself stays without administrator rights.
/// Blocks until it is done, so call it off the UI thread.
pub fn enable_device(instance: &str) -> Result<(), EnableError> {
    // Only an ID that WiSAK can list as disabled WiFi right now.
    if instance.contains('"') || !disabled().iter().any(|d| d.instance == instance) {
        return Err(EnableError::Failed(0));
    }
    let mut dir = [0u16; 260];
    let len = unsafe { GetSystemDirectoryW(Some(&mut dir)) } as usize;
    if len == 0 || len >= dir.len() {
        return Err(EnableError::Failed(0));
    }
    let file = HSTRING::from(format!("{}\\pnputil.exe", text(&dir)));
    let parameters = HSTRING::from(format!("/enable-device \"{instance}\""));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC | SEE_MASK_NOCLOSEPROCESS,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(parameters.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    let com = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
    let started = unsafe { ShellExecuteExW(&mut info) };
    if com.is_ok() {
        unsafe { CoUninitialize() };
    }
    if let Err(e) = started {
        return Err(if e.code() == ERROR_CANCELLED.to_hresult() {
            EnableError::Cancelled
        } else {
            EnableError::Failed(e.code().0 as u32)
        });
    }
    if info.hProcess.0.is_null() {
        return Err(EnableError::Failed(0));
    }
    let mut exit = 0;
    let done = unsafe {
        let waited = WaitForSingleObject(info.hProcess, ENABLE_TIMEOUT_MS);
        let read = GetExitCodeProcess(info.hProcess, &mut exit);
        let _ = CloseHandle(info.hProcess);
        waited == WAIT_OBJECT_0 && read.is_ok()
    };
    match (done, exit) {
        (true, 0) => Ok(()),
        (_, code) => Err(EnableError::Failed(code)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn virtual_adapters_are_left_out() {
        assert!(physical("PCI\\VEN_8086&DEV_A370\\3&11583659&0&A3"));
        assert!(physical("USB\\VID_0BDA&PID_8812\\123456"));
        assert!(!physical("{5D624F94-8850-40C3-A3FA-A4FD2080BAF3}\\VWIFIMP_WFD\\5&1"));
        assert!(!physical("root\\NET\\0000"));
    }

    #[test]
    fn enable_refuses_unknown_devices() {
        assert_eq!(enable_device("PCI\\NOT_A_DEVICE"), Err(EnableError::Failed(0)));
        assert_eq!(enable_device("a\" /reboot \""), Err(EnableError::Failed(0)));
    }
}
