# WiSAK

WiFi Signal Analysis Kit for Windows and macOS, written in Rust: see which channels
nearby WiFi networks use, how they overlap, and which channel your router
should move to, and why.

> Status: early release for Windows and macOS. Linux can be built from source.

![Channel graph, channel advice and network list](docs/images/channels.png)

*All pictures show made-up networks.*

## Features

- **Channel graph** for 2.4, 5 and 6 GHz: each network drawn at its real width,
  with the primary channel darker than the extension, and radar-shared (DFS)
  channels marked.
- **Channel advice**: click your network to see how crowded its channel is and
  the three best alternatives, each with a reason. Several SSIDs from one access
  point count as one. If moving would gain little, WiSAK says to stay.
- **Network list**: channel, width, signal, overlaps, channel busy time (when
  the access point reports it), WiFi generation, security, maker and model.
- **Hidden networks** can be told apart: by the end of their address, by the
  network they probably belong to, and by a name you give them. WiSAK does not
  try to find out their real name.
- **Adapters**: notices when a WiFi adapter is missing, disabled, switched off or
  comes back, and can turn WiFi on or off. With several adapters (for example a
  USB one for 6 GHz) you pick which one scans. No WiFi connection is needed, so
  it also works on a computer that uses a cable.
- **Movement experiment**, off by default: guesses from wavering signals that
  something moves nearby. A toy, not a security feature: no change does not mean
  nobody is there.
- **Terminal version** (`wisak-tui`) with the same graph, advice and list, for
  screens from 800×480 up; see [below](#terminal-version).
- UI languages: 繁體中文, English, 日本語, 한국어.

![Hidden networks with the network they probably belong to](docs/images/hidden.png)

## Terminal version

![The terminal version on a large screen](docs/images/terminal.png)

`wisak-tui` shows the same information in a terminal, without a window system.
A large terminal shows everything at once; a small one, such as a 7 inch
800×480 screen, shows one part at a time with buttons big enough to touch.

![One part at a time on an 800×480 screen](docs/images/terminal-small.png)

It is not part of the downloads yet. Build and start it with:

```sh
cargo tui --demo          # made-up networks
cargo tui                 # scan
cargo tui --help
```

Press `?` for the menu, `q` to quit. The mouse and, where the terminal passes
them on, touches work too. It adapts to terminals with 256 or 16 colors.

- **Linux, Raspberry Pi OS**: see [Linux](#linux) for what scanning needs.
  Chinese, Japanese and Korean need fonts such as `fonts-noto-cjk`. The text
  console without a desktop cannot show them, so WiSAK uses English there and
  shows other characters as `?`.
- **Windows**: scans like the window does. Windows Terminal is recommended.
- **macOS**: only `--demo` for now; macOS gives scan results only to an app that
  may use location.
- Settings and names you give to networks are not saved here, and it does not
  read those of the window.

## Limits

- The advice is an estimate from what one computer hears in one place. The
  weights are ours, not a standard; see [docs/PLAN.md](docs/PLAN.md)
  (Traditional Chinese).
- WiFi adapters cannot see other interference, such as microwave ovens or
  Bluetooth, or bands they do not support. WiSAK then says "not visible" rather
  than "empty".
- WiSAK does not change your router. Set the channel in the router's own
  settings.
- 6 GHz advice covers 5945–6425 MHz, the part open in Taiwan and Europe.

## Install

The downloads are not signed with a paid certificate, so Windows and macOS both
warn on the first start. Only continue if you downloaded WiSAK from this page;
each download has a `.sha256` file to compare.

### Windows

1. Download `wisak-<version>-windows-x64.zip` from [Releases](../../releases)
   and extract it anywhere.
2. Run `wisak.exe`. Windows SmartScreen may warn on the first start
   ("More info" → "Run anyway").
3. Windows only returns scan results when Location services are on and desktop
   apps may use them. If they are off, WiSAK explains this and opens the right
   settings page.

Requires Windows 10 or later. Administrator rights are not needed; only enabling
a disabled adapter shows the Windows administrator prompt. Nothing is installed:
delete the folder to remove it.

### macOS

1. Download `wisak-<version>-macos-universal.zip` from [Releases](../../releases),
   open it, and drag `WiSAK.app` into the Applications folder.
2. Open `WiSAK.app`. macOS says it cannot check the app. Close the message
   without moving the app to the Trash.
3. Open System Settings → Privacy & Security, scroll down, click
   **Open Anyway** next to WiSAK, and confirm. This is needed only once per
   version ([Apple's instructions](https://support.apple.com/en-us/102445)).
4. In WiSAK, click **Allow location** and allow it. macOS shares network names
   only with apps that may use location; WiSAK does not read your location.

Requires macOS 11 or later, on Intel or Apple silicon. Tested on a MacBook Air
only. To remove it, delete the app.

### Linux

There is no download yet; build it as described below. Scanning is new: tried
with simulated WiFi adapters on Ubuntu 24.04, not yet on real ones or on a
Raspberry Pi.

- Needs NetworkManager with its `nmcli` command, which Ubuntu Desktop and
  current Raspberry Pi OS include. WiSAK runs without root.
- Starting a scan and switching WiFi follow NetworkManager's permissions. Over
  SSH it usually refuses both, and the list then only holds what the system
  already knew.
- NetworkManager has one WiFi switch for all adapters, so turning WiFi off
  affects every one of them.

## Build

```powershell
cargo run --release                      # open the window
cargo run -- --demo                      # made-up networks, no WiFi needed
cargo run -- --demo=off                  # also: disabled, none, switch, two, mixed
cargo run --bin wisak-scan -- --mask     # print one scan, names hidden
cargo test --all-features
.\scripts\package.ps1                    # dist\wisak-<version>-windows-x64.zip
```

On macOS `cargo run` opens the window but cannot scan, because only an app may
ask for location. Build the app instead:

```sh
scripts/bundle-macos.sh && open dist/WiSAK.app
scripts/package-macos.sh                 # dist/wisak-<version>-macos-universal.zip
```

Text for the window and the terminal is in [`locales/`](locales), one file per language. To add
one, copy `en.yml`, translate the values, and add the language to `Lang` in
[`src/i18n.rs`](src/i18n.rs) and, if needed, its font in
[`src/theme.rs`](src/theme.rs).

## Privacy

- WiSAK makes no network connections. It never joins a network, captures traffic
  or reads saved passwords. Makers are looked up in a built-in list.
- Scan results are never saved. WiSAK stores its settings, window layout and the
  names you give to networks, together with those networks' addresses (BSSIDs),
  in `%APPDATA%\wisak` on Windows and `~/Library/Application Support/wisak` on
  macOS.
- SSIDs and BSSIDs can reveal where you are. Tick **Hide names** (or use
  `--mask`) before sharing a screenshot or attaching one to an issue.

## License

[MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option. Licenses of
the software and data built in are in
[THIRD-PARTY-LICENSES.txt](THIRD-PARTY-LICENSES.txt).
