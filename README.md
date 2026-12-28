# WiSAK

WiFi Signal Analysis Kit for Windows, written in Rust: see which channels
nearby WiFi networks use, how they overlap, and which channel your router
should move to, and why.

> Status: early release, Windows only. macOS is planned for v0.2.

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
- UI languages: 繁體中文, English, 日本語, 한국어.

![Hidden networks with the network they probably belong to](docs/images/hidden.png)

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

1. Download `wisak-<version>-windows-x64.zip` from [Releases](../../releases)
   and extract it anywhere.
2. Run `wisak.exe`. It is not code-signed, so Windows SmartScreen may warn on
   the first start ("More info" → "Run anyway").
3. Windows only returns scan results when Location services are on and desktop
   apps may use them. If they are off, WiSAK explains this and opens the right
   settings page.

Requires Windows 10 or later. Administrator rights are not needed; only enabling
a disabled adapter shows the Windows administrator prompt. Nothing is installed:
delete the folder to remove it.

## Build

```powershell
cargo run --release                      # open the window
cargo run -- --demo                      # made-up networks, no WiFi needed
cargo run -- --demo=off                  # also: disabled, none, switch, two, mixed
cargo run --bin wisak-scan -- --mask     # print one scan, names hidden
cargo test
.\scripts\package.ps1                    # dist\wisak-<version>-windows-x64.zip
```

Text for the window is in [`locales/`](locales), one file per language. To add
one, copy `en.yml`, translate the values, and add the language to `Lang` in
[`src/i18n.rs`](src/i18n.rs) and, if needed, its font in
[`src/theme.rs`](src/theme.rs).

## Privacy

- WiSAK makes no network connections. It never joins a network, captures traffic
  or reads saved passwords. Makers are looked up in a built-in list.
- Scan results are never saved. WiSAK stores its settings, window layout and the
  names you give to networks, together with those networks' addresses (BSSIDs),
  in `%APPDATA%\wisak`.
- SSIDs and BSSIDs can reveal where you are. Tick **Hide names** (or use
  `--mask`) before sharing a screenshot or attaching one to an issue.

## License

[MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option. Licenses of
the software and data built in are in
[THIRD-PARTY-LICENSES.txt](THIRD-PARTY-LICENSES.txt).
