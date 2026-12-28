//! Who made an access point, from the first three bytes of its address.

use std::collections::HashMap;
use std::sync::LazyLock;

/// Name, tab, prefixes in hex without separators; see `data/README.md`.
static TABLE: LazyLock<HashMap<u32, &'static str>> = LazyLock::new(|| {
    let lines = include_str!("../data/vendors.txt").lines().filter(|l| !l.starts_with('#'));
    let mut table = HashMap::new();
    for (name, prefixes) in lines.filter_map(|l| l.split_once('\t')) {
        for i in (0..prefixes.len()).step_by(6) {
            let prefix = prefixes.get(i..i + 6).and_then(|p| u32::from_str_radix(p, 16).ok());
            table.extend(prefix.map(|p| (p, name)));
        }
    }
    table
});

/// The address was made up by the device, so it names no vendor.
pub fn is_local(bssid: [u8; 6]) -> bool {
    bssid[0] & 2 != 0
}

pub fn lookup(bssid: [u8; 6]) -> Option<&'static str> {
    if is_local(bssid) {
        return None;
    }
    TABLE.get(&u32::from_be_bytes([0, bssid[0], bssid[1], bssid[2]])).copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_vendors() {
        assert_eq!(lookup([0, 0, 0, 1, 2, 3]), Some("XEROX"));
        assert!(TABLE.len() > 35_000);
        // A made-up address must not be read as a vendor's.
        assert_eq!(lookup([2, 0, 0, 1, 2, 3]), None);
    }
}
