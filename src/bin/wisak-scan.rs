//! Scan once and print the result.

use std::process::ExitCode;

use wisak::model::{self, Network};
use wisak::scan;

const USAGE: &str = "\
Usage: wisak-scan [--cached] [--mask]
  --cached  list what the system already knows, without a new scan
  --mask    hide SSIDs and the device part of BSSIDs (for sharing output)";

fn main() -> ExitCode {
    let (mut request, mut mask) = (true, false);
    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "--cached" => request = false,
            "--mask" => mask = true,
            _ => {
                eprintln!("{USAGE}");
                return ExitCode::from(2);
            }
        }
    }
    let adapters = match scan::scan(request, None) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("Scan failed: {e}");
            return ExitCode::FAILURE;
        }
    };
    if adapters.is_empty() {
        eprintln!("No WiFi adapter found");
        return ExitCode::FAILURE;
    }
    let mut ok = true;
    for a in adapters {
        println!("{} ({})", a.name, if a.fresh { "new scan" } else { "cached results" });
        if scan::cannot_see_6ghz(a.generation) {
            println!("  This adapter cannot see 6 GHz");
        }
        match a.result {
            Ok(list) => {
                let mut networks = Vec::new();
                model::merge(&mut networks, &list);
                print_list(networks, mask);
            }
            Err(e) => {
                ok = false;
                eprintln!("  {e}");
            }
        }
    }
    if ok { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}

fn print_list(mut list: Vec<Network>, mask: bool) {
    list.sort_by_key(|n| (n.primary, -n.rssi));
    println!(
        "  {:<4} {:>3} {:>7} {:>9} {:>5} {:<10} {:>4} {:<10} {:<17} SSID",
        "Band", "Ch", "Width", "MHz", "dBm", "Gen", "Busy", "Security", "BSSID"
    );
    for n in &list {
        let ssid = match (n.ssid.as_str(), mask) {
            ("", _) => "(hidden)",
            (_, true) => "(masked)",
            (s, false) => s,
        };
        println!(
            "{} {:<4} {:>3} {:>6}{} {:>9} {:>5} {:<10} {:>4} {:<10} {:<17} {}",
            if n.connected { "*" } else { " " },
            n.band.label(),
            n.channel.map_or("?".into(), |c| c.to_string()),
            n.width_label(),
            if n.odd { "!" } else { " " },
            format!("{}-{}", n.span.low(), n.span.high()),
            n.rssi,
            n.generation_label(),
            n.busy().map_or("-".into(), |b| format!("{b}%")),
            n.security,
            n.bssid_label(mask),
            ssid,
        );
    }
    println!("  {} BSS. * connected, ! elements and frequency disagree", list.len());
}
