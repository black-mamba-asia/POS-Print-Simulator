# POS Print Simulator (Rust)

Native desktop app that pretends to be a **network thermal printer**. It listens
on TCP **port 9100** (RAW / JetDirect, the protocol POS apps and the Windows
"Standard TCP/IP Port" use) and shows every ESC/POS job as a 32, 42 (default)
or 48 column receipt.

It uses **no browser engine**: the UI is native (egui + OpenGL via glow),
with a **system tray** icon and a **stay-on-top** pinned mode.

## Using it

1. Run `posprint-sim`. Allow it through the firewall on private networks so a
   POS on another PC/tablet can reach it.
2. The top bar shows the address to print to, e.g. `192.168.1.20:9100`
   (click it to copy; the 📋 button copies the IP, the port or the machine
   name separately).
3. In the POS, set the receipt printer to **Network/LAN/Ethernet** with that IP
   and port 9100.
4. **Test Print** sends a sample receipt through the same TCP path.

UI: job list (☰), history navigation (‹ › or ←/→, with `2/12` position), paper
width 32/42/48 (re-renders instantly), zoom (−/+ or Ctrl + scroll, saved), last
300 jobs, copy text, save `.txt`, save raw `.bin`, export `.png`, hex dump,
open or drag-and-drop `.bin`/`.prn` files, a sound on new jobs, Settings
(port, bind address, idle timeout, mDNS announcement, close-to-tray) and
About.

### Printer address

The address in the top bar is this PC's LAN address and the printer port. It is
re-checked every few seconds, so when DHCP hands out a new address the bar, the
window title and the 📋 menu follow it and a short message says the address
changed.

**When the IP keeps changing**, print to the machine *name* instead. The 📋
menu copies `<name>.local:9100` (for example `kasir-01.local:9100`). That name
is resolved by mDNS, which is built into macOS and Windows 10+, and comes from
`avahi-daemon` on Linux; nothing has to be configured in this app, the OS
already answers for it. Two things to check first:

- The POS has to accept a name in the printer field. Many POS apps (especially
  on Android) validate the field as four numbers and reject a name — then the
  name is of no use and a **DHCP reservation** on the router (a fixed lease for
  this PC's MAC address) or a static IP is the dependable fix.
- `.local` resolution needs mDNS on the POS device and a network that does not
  block multicast (guest/isolated Wi-Fi often does).

On every interface the simulator accepts both IPv4 and IPv6, because a name
often resolves to an IPv6 address first (it does on macOS), and an IPv4-only
printer would look offline to such a POS.

### Found without typing an address (mDNS)

The simulator announces itself on the LAN over mDNS/DNS-SD as
`_pdl-datastream._tcp` — the type real RAW/JetDirect printers use — under the
name **POS Print Simulator (`<machine>`)**. A POS with a "search for printer"
button, and the Add Printer dialog of Windows and macOS, then find it without
anyone typing an address at all, and the announcement carries the current IPs,
so it follows a DHCP change by itself.

The announcement publishes a name of its own, `<machine>-posprint.local`, and
never touches the `<machine>.local` record the operating system already owns.
Nothing is sent outside the local network. Switch it off in **Settings**
("Announce this printer on the network") or with `-nomdns`. Only a graceful
quit withdraws the announcement; after a kill it expires on its own (2 min).

Check it by hand with `dns-sd -B _pdl-datastream._tcp` (macOS),
`avahi-browse -r _pdl-datastream._tcp` (Linux) or `dns-sd -B` from Bonjour
Print Services on Windows.

The port is set in **Settings** (default **9100**, with a *Default* button to
put it back) or with `-port` on the command line, and is saved in the config.
Changing it restarts the listener right away. On macOS and Linux a port below
1024 needs administrator rights.

### Stay on top (📌)

The pin button turns the window into a 300 px, always-on-top receipt viewer
with its own zoom (the receipt always fits the width). ‹ › and the arrow keys
still browse history. Going back to an older job stops "follow newest" until
you return to the newest one. ↔ resets the width to 300 px.

### System tray

Closing the window hides it to the tray; the printer keeps listening. The tray
menu has Show/hide, Stay on top, Test print and Quit. Launching the app again
also brings the window back (single instance).

## ESC/POS support

| Area | Commands |
|---|---|
| Text | LF, CR, HT, `ESC @`, `ESC !`, `ESC E`/`G`, `ESC -` (1/2 dot), `ESC M` (Font A/B), `GS !` (1–8x), `GS B`, `ESC a`, `ESC D`, `ESC $` / `ESC \`, `ESC 2`/`ESC 3`, `ESC t` (PC437, PC850, PC858, PC866, WPC1252) |
| Paper | `ESC d`, `ESC J`, `GS V` (full/partial, with feed), `ESC i`/`ESC m` |
| Images | `GS v 0`, `ESC *` (8/24 dot, strips merged), `GS ( L` / `GS 8 L` (store + print), `GS *` + `GS /` |
| Codes | `GS k` UPC-A/EAN13/EAN8/CODE39/ITF/CODABAR/CODE93/CODE128 (**real, scannable bars**), `GS ( k` QR (**real, scannable**), PDF417 and other 2D codes (illustration + data text) |
| Other | `ESC p` / `DLE DC4` (cash drawer), `FS p` and NV graphics (placeholder) |
| Status (answered) | `DLE EOT n`, `GS r n`, `GS I n`, answered while the job streams |

Widths work like a real printer: the paper is `columns × 12` dots
(384 = 58 mm, 576 = 80 mm). Font A is 12×24 dots and Font B 9×17, so Font B
fits 42/64 columns. Double-width characters take two columns, and long lines
wrap. Receipts are drawn at printer resolution (1 dot = 1 pixel at 100%).
Unknown commands are skipped and listed as warnings above the receipt.

## Command line

```
posprint-sim -port 9100 -cols 42          # defaults are saved in the config
posprint-sim -nowindow                    # headless: jobs are written to the log as text
posprint-sim -nomdns                      # do not announce the printer on the LAN
posprint-sim -ui 127.0.0.1:9181 -port 9101  # second instance
```

`-ui` is now only the local single-instance control address. Config and log
live in `%AppData%\posprint-sim\` (Windows), `~/.config/posprint-sim/` (Linux)
or `~/Library/Application Support/posprint-sim/` (macOS).

## `sendprint` (QA tool)

```
sendprint -host 192.168.1.20:9100 -sample -cols 32
sendprint -host 127.0.0.1:9100 -text "Hello\nLine 2"
sendprint -host 127.0.0.1:9100 capture.bin
```

## Building

Rust 1.85+ (tested with 1.97).

```
cargo test --workspace
cargo build --release -p posprint-sim -p sendprint
```

Linux build packages (Debian/Ubuntu): `libxkbcommon-dev libgl1-mesa-dev libasound2-dev`.
At runtime Linux needs X11 or Wayland, OpenGL, `libxkbcommon-x11`, ALSA, and a
StatusNotifierItem tray host for the tray icon (KDE, most panels; GNOME needs
the AppIndicator extension). Without a tray host the app still runs, and
closing the window quits.

`build.sh` builds for the current OS into `dist/`. On macOS the result is
`POS Print Simulator.app`: double-click it (no Terminal window), or drag it to
Applications. For command-line flags run
`"POS Print Simulator.app/Contents/MacOS/posprint-sim" -port 9101`. On Windows
the release `.exe` has its icon embedded and opens without a console. The app
is not notarized, so on another Mac Gatekeeper blocks the first launch until it
is allowed in System Settings > Privacy & Security.

The icon files are in `crates/app/assets`; regenerate them with
`cargo run -p posprint-sim --example make_icons`.

 `.github/workflows/build.yml`
builds Windows, Linux and macOS (Intel + Apple Silicon) binaries on GitHub
Actions.

## Distribution

`build.sh` produces a folder you can zip and hand over: the app itself, plus
`sendprint` and this README. `sendprint` is a QA tool, not part of the app —
it stays *next to* the `.app` / `.exe` and is not inside the package that goes
to a store.

### macOS, outside the App Store

This is the usual route for a tool like this, and it needs no review:

1. Sign with a **Developer ID Application** certificate and the hardened
   runtime (an Apple Developer Program membership gives you the certificate):
   `codesign --force --deep --options runtime --timestamp --sign "Developer ID Application: NAME (TEAMID)" "POS Print Simulator.app"`
2. Notarize the result and wait for Apple's answer:
   `ditto -c -k --keepParent "POS Print Simulator.app" upload.zip`
   `xcrun notarytool submit upload.zip --keychain-profile PROFILE --wait`
   (create `PROFILE` once with `xcrun notarytool store-credentials`)
3. Staple the ticket so it also works offline:
   `xcrun stapler staple "POS Print Simulator.app"`, then check with
   `spctl -a -vvv "POS Print Simulator.app"`.

Without those steps the bundle carries only the ad-hoc signature
`bundle-macos.sh` applies, which is enough on the machine that built it;
on any other Mac Gatekeeper blocks the first launch until the app is allowed
in System Settings > Privacy & Security.

The Mac App Store is a different matter: it requires the App Sandbox, and
whether the mDNS announcement works inside the sandbox has not been tested —
switch it off there if it does not.

### Microsoft Store (MSIX)

`packaging/windows/` holds the package manifest, the tile images
(regenerated by `cargo run -p posprint-sim --example make_icons`) and
`make-msix.ps1`, which builds the release `.exe` and packs it:

```powershell
packaging\windows\make-msix.ps1 -IdentityName <Partner Center name> -Publisher "CN=<Partner Center publisher>"
```

Both values come from **Partner Center > Product > Product identity** and have
to match it exactly. The resulting `.msix` is uploaded unsigned: Partner Center
signs it. `-SelfSign` additionally writes a copy signed with a throw-away
certificate, for installing on your own machine to test; that copy cannot be
uploaded.

The app runs at full trust in the package (`runFullTrust`), so the TCP
listener and the mDNS announcement work as they do outside it. The first
launch still raises the Windows Defender Firewall prompt, which has to be
allowed for private networks before another PC can print to the simulator.

The tiles carry no scale qualifier, so the package needs no `.pri` file. If
Partner Center asks for scaled tiles later, add `.scale-100`/`.scale-200`
copies and a `makepri` step.

`.github/workflows/build.yml` packs the `.msix` on every push, from the same
script. Set the repository variables `MSIX_IDENTITY_NAME` and `MSIX_PUBLISHER`
to the Partner Center values and the artifact is the one to upload; without
them it is built with a test identity, named
`posprint-sim-msix-test-identity`, only to prove the packaging still works.

## Layout

```
crates/escpos     tokenizer, interpreter (blocks), 1-bit renderer, status replies, builder + sample receipt, tests
crates/printer    TCP 9100 listener (thread per connection, IPv4+IPv6), job store (300), config, LAN address/host name, mDNS announcement
crates/app        egui window, tray, pinned mode, single instance, sound, logging (binary: posprint-sim)
crates/sendprint  QA sender (binary: sendprint)
packaging/windows MSIX manifest, tiles and packaging script for the Microsoft Store
```

## Notes

- `-keep` forces close-to-tray, for scripts that rely on it.
- The status reply bytes, the built-in sample receipt, the 3 s idle-timeout
  default and the Font B column mapping follow the Epson ESC/POS reference.
  Check them against the printer you are simulating if a POS depends on
  exact values.

## License

POS Print Simulator — by **Black Mamba Asia**.

Released into the **public domain** under [The Unlicense](LICENSE): use it,
change it, sell it, with or without credit. No rights reserved.

That covers this project's own code only. The binary also carries third-party
code and two embedded fonts whose own licenses (MIT, Apache-2.0, BSD, Zlib,
MPL-2.0, OFL-1.1, Ubuntu Font Licence) still ask for their notices to travel
with it; those have to be shipped alongside any build you distribute.
