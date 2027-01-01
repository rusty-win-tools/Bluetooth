<p align="center"><img src="docs/images/banner.svg" width="100%" alt="Rusty Bluetooth: Manage paired devices, battery and profiles"></p>
<h1 align="center"><img src="docs/images/icon.svg" width="40" height="40" align="middle" alt=""> Rusty Bluetooth</h1>
<p align="center">
  <a href="https://github.com/rusty-win-tools/Bluetooth/actions/workflows/windows.yml"><img src="https://github.com/rusty-win-tools/Bluetooth/actions/workflows/windows.yml/badge.svg?branch=main" alt="Windows CI and release"></a>
  <a href="https://github.com/rusty-win-tools/Bluetooth/actions/workflows/security.yml"><img src="https://github.com/rusty-win-tools/Bluetooth/actions/workflows/security.yml/badge.svg?branch=main" alt="Repository security"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue" alt="MIT license"></a>
</p>

Manage paired devices, battery and profiles.

## Windows downloads

Choose the download that matches **Settings > System > About > System type**. No GitHub account is required.

| Your PC | Installer | Portable |
| --- | --- | --- |
| Intel or AMD (x64) | [Install x64](https://github.com/rusty-win-tools/Bluetooth/releases/latest/download/Bluetooth-windows-x64.msi) | [x64 ZIP](https://github.com/rusty-win-tools/Bluetooth/releases/latest/download/Bluetooth-windows-x64.zip) |
| Windows on Arm (ARM64) | [Install ARM64](https://github.com/rusty-win-tools/Bluetooth/releases/latest/download/Bluetooth-windows-arm64.msi) | [ARM64 ZIP](https://github.com/rusty-win-tools/Bluetooth/releases/latest/download/Bluetooth-windows-arm64.zip) |

- **Installer:** Close the app before updating. Run the MSI, then open **Rusty Bluetooth** from Start. It installs for your account only. Uninstall in **Settings > Apps** without removing your data or portable copies.
- **Portable:** Extract the **entire ZIP** into a new folder and run `Bluetooth.exe`. Keep `rusty-bluetooth-engine.exe`, the runtime, resources and subfolders together.

Both formats contain the WinUI 3 app, its local Rust engine, .NET and the Windows App SDK.
`Bluetooth.exe` alone is not a portable copy. To check the download in PowerShell, run
`Get-FileHash .\Bluetooth-windows-x64.msi -Algorithm SHA256`, replacing the filename with your MSI or ZIP.
Compare the hash with the entry in [SHA256SUMS.txt](https://github.com/rusty-win-tools/Bluetooth/releases/latest/download/SHA256SUMS.txt) from the same release.

## Using Bluetooth

**Devices** reads the Windows paired list. **Profiles** saves named sets of
actions. **Sessions** shows what this app is actually holding and the result of
each action. **Pair & settings** opens Windows' own pairing and audio controls.
Use a current Windows 10 or 11 desktop with a working Bluetooth adapter and
drivers. Some controls depend on the Windows version, hardware and accessory.

### Pair and inspect devices

1. Choose **Pair in Windows** or **Pair & settings > Open Bluetooth settings**.
   Turn on Bluetooth, put the accessory into pairing mode and choose
   **Add device > Bluetooth** in Windows. Check any code on both devices and
   complete the Windows prompt. Remove or re-pair devices there too.
2. Return to **Devices** and press **F5** or choose **Refresh**. The app reads
   paired Classic and Low Energy association endpoints in the background.
   It does not start an unpaired-device discovery session. A dual-mode
   accessory may have two rows because the transports have different controls.
3. Filter with **Ctrl+F** by name, address or Windows endpoint ID. Select a row
   for its identity, battery sources, connection and supported actions.
   **Connected** is a Windows snapshot, not proof that a particular audio
   route is active. **Unknown** means Windows did not report the state.
4. Enable **Every 30s** to refresh while using the Devices page. This is off
   at launch and does not initiate GATT reads or apply a profile. Expand any
   Windows availability warning to see which query failed. A radio or one
   transport can be unavailable even if the other list is populated.

### Check battery levels

- **Windows battery** uses the system battery-life property when available.
  For missing readings the app checks the local Plug and Play Bluetooth battery
  property by device container ID. If several driver readings share a container,
  it shows the lowest valid one. Windows values can be cached, even offline.
- For an LE endpoint, choose **Read GATT battery** to request an uncached
  read of the standard Battery Service (`0x180F`) and Battery Level (`0x2A19`).
  This can briefly connect to the device and may prompt for access. Wake the
  accessory and keep it in range. The app reads the first usable standard
  service; it does not identify separate earbuds, cases or proprietary sensors.
- A successful direct reading takes priority for five minutes. After that the
  detail marks it stale and the list uses Windows' value, if any. The low
  battery filter includes 0–20%. **Not reported** is not 0%. Unsupported
  services, invalid values, denied reads and unreachable devices are not
  presented as successful measurements.

### What the connection controls do

- **Keep LE link** requests a Windows `GattSession` with `MaintainConnection`.
  It checks driver support before requesting the link. **LE requested ·
  waiting** is not connected: Windows can keep trying while this app is open.
  **GATT active** means Windows reports an active app session. Maintaining a
  link can use accessory power. This is not a HID, audio or serial connection.
- **Receive audio** is available for paired Classic sources Windows identifies
  for `AudioPlaybackConnection`, for example a compatible phone streaming
  **to this PC**. Check the PC volume first. Start playback on the source after
  the audio connection opens. This does not connect a headset for PC output.
  Incoming audio support requires Windows 10 version 2004 or later and
  compatible drivers. Some sources allow only one receiver.
- **Release session** closes this app's request. **Sessions > Release all**
  releases all its requests. Closing the app also releases its handles.
  Windows and other apps can keep a device connected. Release never unpairs it.
- **Check only** reports the current Windows connection snapshot without
  opening a session. Use this for devices managed entirely by Windows.

Windows does not expose a universal connect/disconnect switch for every paired
device. For headphones, speakers, mice and keyboards, use **Bluetooth settings**;
choose audio output or input in **Sound settings**. The app does not install
drivers, toggle Bluetooth services, force disconnections or silently change
pairing, radio power or default audio routes.

### Create and apply saved profiles

1. Choose **Profiles > New profile**, or **New profile** on a selected device.
   Give it a unique name of up to 48 characters. Choose an action for each
   endpoint, leaving other devices **Not included**. Use the order controls
   to move or remove steps. A draft stays available as you navigate pages.
2. Choose **Save profile**. Saving is not applying. Keep up to 24 profiles with
   1–32 endpoints each. For example, “Desk” can request a sensor link, receive
   audio from a phone and check a keyboard. A second profile can release the
   two app-managed connections.
3. Choose **Review & apply**, check the devices and choose **Apply now**.
   Opening a session directly from Devices also requires confirmation.
   Windows IDs and transport, not friendly names, identify targets. Paired
   endpoints and capabilities are rechecked before opening sessions. If a
   device was re-paired, edit the profile to replace the old endpoint.
4. Read the individual results on **Sessions**. A missing or unsupported
   target does not stop other steps. **Cancel** asks Windows to cancel pending
   work and skips remaining steps; already completed actions are not rolled
   back. Use **Release** to end an unwanted session. Refresh Devices after
   applying to obtain a new Windows snapshot.

Profiles run only on request. Editing or deleting a profile does not change
existing sessions. The app holds up to 32 sessions; Windows or the adapter may
allow fewer. Session states update in the background between jobs. A closed
audio connection can be released or opened again.

### Permissions, troubleshooting and data handling

Allow Bluetooth access when Windows requests it. Radio status, device
properties, GATT or audio can be restricted independently by drivers, privacy
settings or organization policy. If a call times out, check power, range,
pairing and competing apps, then refresh and try again. Individual asynchronous
Windows operations have a 20-second wait limit. The app does not bypass access
controls or require an account.

The app stores `profiles.json` in `%LOCALAPPDATA%\Rusty\Bluetooth.WinUI`. It contains
plain-text profile names, actions, transport types, device names and Windows IDs,
which can include hardware addresses. Protect this folder. The app refuses to
overwrite an unreadable or externally changed library; close it and back up the
file before repairing or renaming it. `appearance`, `worksets.txt` and
`session.lock` are local to the same folder.

Device snapshots, direct battery readings and action results stay in memory.
The app does not record audio, collect pairing codes, upload device information
or sync profiles. Pairing records and system-managed playback belong to Windows.
Removing app settings does not remove Windows pairings.

## App updates

**App updates > Check for updates** compares this copy with the latest stable release on GitHub.
Turn on **Check automatically** for daily checks while the app is open and an in-app notice for each new version.
Checks are optional and off by default. They request only this app's public release address, never upload
your files or install anything. Check preferences and results are saved locally.

## Worksets and offline guide

Open **Worksets** from the sidebar or press **Ctrl+Alt+J**. Search page names,
saved worksets and the built-in guide. Press Enter to open the first matching page.
Choose **Build**, add pages in the order you use them, rearrange the steps and
save a named workset. Reopen it under **Saved** and choose a step to go there.
Press **Ctrl+Alt+J** again to pick up at the next step. A step changes the view;
it never automatically runs a command. Up to 24 worksets are stored locally in
`worksets.txt` alongside appearance settings.

## WinUI 3 and local builds

The Windows downloads use WinUI 3 and a local Rust engine. Settings and
Worksets live in `%LOCALAPPDATA%\Rusty\Bluetooth.WinUI`, separate from the classic app.

For a framework-dependent build, use the .NET 10 SDK, Windows App Runtime 2, stable Rust
for MSVC, Visual C++ tools and the Windows SDK:

```powershell
dotnet build .\winui\RustyBluetooth.csproj -c Release -r win-x64 -p:Platform=x64
cargo test --locked --release --manifest-path .\winui\engine\Cargo.toml
```

Open `Bluetooth.exe` in the build output. Keep `rusty-bluetooth-engine.exe` and
the other output files beside it. Press **Ctrl+Alt+J** for Worksets and help.

For a self-contained build, run `.\release.ps1` from the repository root.
It checks the Rust engine, publishes the WinUI project and verifies the ZIP
under `dist`. The root Cargo project also contains the classic interface.
GitHub Actions builds x64 and ARM64, checks the installers against the ZIPs,
and publishes both formats and checksums only for the PR merge at the tip of `main`.

## Build

Use stable Rust with the MSVC toolchain, Visual Studio C++ build tools and the Windows SDK. Run `cargo test --locked` and `cargo clippy --locked --all-targets -- -D warnings`.

For a native WinUI build, run `.\release.ps1 -Architecture x64` or `.\release.ps1 -Architecture arm64` with the corresponding Rust target and MSVC libraries installed. Run tests on the target architecture when cross-compiling.

### Build the Windows installer

From the repository root in PowerShell 7.3 or later, with the .NET 10 SDK:

```powershell
.\release.ps1 -Architecture x64
.\installer\build.ps1 -Architecture x64
```

Use `arm64` in both commands for Windows on Arm. The installer script restores WiX 5.0.2
in a temporary folder and checks every installed file against the ZIP before writing
the MSI to `dist`.
