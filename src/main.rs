//! WiSAK window: channel graph and network list.

// Hide the console window in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use eframe::egui;

rust_i18n::i18n!("locales", fallback = "en");

mod app;
mod chart;
mod demo;
mod i18n;
mod theme;
mod worker;

fn main() -> eframe::Result {
    // Made-up networks, for screenshots and for machines without WiFi.
    let demo = std::env::args()
        .find_map(|a| a.strip_prefix("--demo").map(|k| k.trim_start_matches('=').to_string()));
    // The same picture as the executable's icon (embedded by build.rs).
    let icon = include_bytes!("../assets/icon-256.png");
    let icon = eframe::icon_data::from_png_bytes(icon).expect("icon is a valid PNG");
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("WiSAK")
            .with_icon(icon)
            .with_inner_size([1180.0, 780.0])
            .with_min_inner_size([900.0, 560.0]),
        ..Default::default()
    };
    eframe::run_native("wisak", options, Box::new(move |cc| Ok(Box::new(app::App::new(cc, demo)))))
}
