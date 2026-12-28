parking_lot_core 0.9.12 from crates.io (MIT OR Apache-2.0), unchanged except
that `build.rs` is gone. It only detected ThreadSanitizer builds, which WiSAK
does not use. On one development machine Kaspersky quarantined the compiled build
script (HEUR:Trojan.Win32.Sdum.gen, a heuristic match that looks like a false
positive), which stopped every build. Delete this folder and `[patch.crates-io]` in Cargo.toml to go back.
