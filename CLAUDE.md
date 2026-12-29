# WiSAK

WiFi channel analyzer in Rust for Windows, macOS and Linux. Read
[docs/PLAN.md](docs/PLAN.md) before changing code and update its progress when a task is done.

Key rules:
- Scan only: never connect to or disconnect from a network, send crafted frames, capture packets or read saved passwords.
- Only `set_radio` (WiFi on/off) and `enable_device` (runs `pnputil /enable-device` behind the UAC prompt) change the
  system, only when the user presses the button. Turning off a connected adapter asks first. WiSAK never runs elevated.
- The computer may have no adapter, a disabled one, or WiFi off at any time; the window must follow without a restart.
- No network connections. Only settings, window layout and names the user gives to networks (by BSSID) are
  saved, never scan results.
- macOS scanning works only from `dist/WiSAK.app` (`scripts/bundle-macos.sh`), after the user allows location; WiSAK never reads the location.
- Linux: read results from the kernel (nl80211), change things only through `nmcli`; WiSAK needs no root.
- Beacon data is untrusted: bounds-check every read in `ie.rs` and `scan/linux.rs`, never panic on it.
- The window (`app.rs`, `chart.rs`, feature `gui`) and the terminal version (`src/bin/wisak-tui/`, feature `tui`) only draw;
  state and actions they share go in `session.rs`.
- Terminal version: draw in full color and let `look.rs` reduce it; it must work at 56×16, by keyboard alone and by touch alone.
- Platform code stays in `src/scan/`; `advice.rs`, `channel.rs`, `ie.rs`, `model.rs`, `motion.rs` and `vendor.rs` must build and test on every platform.
- Every user-visible string in the window or terminal version goes into all four `locales/*.yml` files.
- eframe stays on `default-features = false` with `glow`: wgpu uses far more memory.
- After changing dependencies run `python scripts/licenses.py`; screenshots in `docs/images/` come from `--demo` only.
- Never commit real SSIDs or BSSIDs, including in tests, screenshots and docs.
- Do not claim what the adapter cannot see: no non-WiFi interference; an unsupported band is "not visible", not "empty".
- The movement experiment (`motion.rs`) is a toy: off by default, never presented as security or as proof that nobody is there.
- Text for users in Traditional Chinese uses Taiwan wording.
- `cargo build` and `cargo clippy --all-targets --all-features -- -D warnings` must finish with no warnings.
