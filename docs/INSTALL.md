# Download and installation

Available for Windows 10/11, with a native Linux port for Wayland / KDE Plasma.

- **[Setup](https://github.com/Zeluqe/CutGut/releases/latest)** (`CutGut-Setup-<version>.exe`) – standard installation for Windows.
- **[Portable](https://github.com/Zeluqe/CutGut/releases/latest)** (`CutGut-portable.zip`) – unpack the whole package, then run
  `CutGut.exe` without installing. The package contains `portable.txt`,
  `assets/backgrounds` and `licenses/`.
- **CLI** (`cutgut-cli.zip`) – command-line version for scripts and terminal use.

Download them from the [latest release](https://github.com/Zeluqe/CutGut/releases/latest), or [build it from source](BUILDING.md).

On Linux, the `v0.4.4` release includes a ready `CutGut-linux-x86_64.tar.gz` package; you can also build CutGut from source.

The setup is per-user and does not need administrator rights. It installs into
`%LOCALAPPDATA%\Programs\CutGut`, adds a Start menu shortcut, optionally a desktop shortcut, and an
uninstaller. User data, settings and logs stay in `%APPDATA%\CutGut`. The portable package
works the same way without the shortcut or uninstaller.

Run the setup, or unpack `CutGut-portable.zip` and run `CutGut.exe` from the extracted folder.

## Requirements

CutGut supports Windows 10/11. Linux-specific requirements are in [Linux port](#linux-port).

- Windows 10 or 11 (the app uses `waveOut`, OLE drag-out and `%APPDATA%`).
- CutGut needs [FFmpeg](https://ffmpeg.org/) to process videos. Don't have it installed? You can download it directly from the app on first launch.
- For hardware encoding: a current NVIDIA or AMD driver. AV1 hardware encoding needs an
  RTX 40-series / RDNA 3 card or newer; older GPUs fall back to CPU.

## Linux port

> The project is developed in [Zeluqe/CutGut](https://github.com/Zeluqe/CutGut).
> [Linux port](#linux-port) lists Linux-specific behavior; Windows and advanced technical
> documentation is in [Advanced documentation](ADVANCED.md).

CutGut builds and runs natively on Linux. It keeps the engine, the editor and the gallery;
the platform-specific parts are what change:

- **Recorder** — [gpu-screen-recorder](https://git.dec05eba.com/gpu-screen-recorder/about/)
  owns capture, hardware encoding and the replay buffer in place of the Windows capture
  engine. A saved replay is remuxed into CutGut's clip naming with the `cutgut_game`
  container tag and a `.cutgut.json` sidecar. Capture falls back to the screen-cast portal
  when direct capture fails.
- **Hardware export encoding** — VA-API support for H.264, HEVC and AV1 on supported
  Linux GPUs.
- **Global hotkey** — bound through the XDG GlobalShortcuts portal; Wayland never hands raw
  key events to a client.
- **Tray** — a StatusNotifierItem (`ksni`) with the same actions as the Windows
  notification-area icon.
- **Window management** — minimising and raising the window goes through KWin on the session
  bus, because winit can do neither on Wayland.
- **Game detection** — the focused window is named through `kdotool`, `xdotool` or `xprop`,
  and only counts as a game on a positive signal (Steam app id or a known binary name).
  The gallery groups a recorded clip by the game stored in its sidecar.
- **Clip cue** — a short two-note WAV played through `pw-play`, `paplay` or `aplay`.
- **Autostart and config** — `$XDG_CONFIG_HOME/autostart/cutgut.desktop` instead of the
  `HKCU` Run key, and `$XDG_CONFIG_HOME/CutGut` instead of `%APPDATA%`. Logs are in
  `$XDG_CONFIG_HOME/CutGut/logs`.
- **Audio tracks** — every application is recorded on exactly one track, and the split is
  there whether a game is in front or not. The recorder names the applications that are
  playing: the game in front gets a track of its own (asked for under its binary name, its
  window class and its display name, so a game launched after capture started is picked
  up), then Discord, then everything else that is playing. A catch-all track leaves all of
  them out at once, so nothing is recorded twice and an application that starts playing
  later still ends up on the catch-all. Applications you never want recorded are left out
  of it as well.

### Requirements

- Linux with Wayland and KDE Plasma — the window management talks to KWin.
- `gpu-screen-recorder` for the recorder, and `ffmpeg` with `ffprobe` in `PATH` for exports.
  The first-run dialog points at the distribution's package; nothing is downloaded.
- `xdg-desktop-portal` with GlobalShortcuts (the clip hotkey) and ScreenCast (capture
  fallback).
- `kdotool`, `xdotool` or `xprop` for game detection, and `pw-play`, `paplay` or `aplay`
  for the clip cue. Each is optional: the feature that needs a missing one stays off.

### Build and run

```sh
cargo build --release --manifest-path cutgut-gui/Cargo.toml
cp target/release/cutgut-gui ~/.local/bin/
```

The workspace builds into `target/` at the repository root, so that is where the
binary lands.

### Limitations of the port

- There is no per-application level meter, so the recorder cannot auto-detect which
  applications are sounding the way the Windows engine does.
- An application that starts playing after the capture does gets no track of its own: it is
  recorded on the catch-all track until the session restarts. The recorder restarts the
  session by itself when a new game appears.
- The hotkey needs a portal that implements GlobalShortcuts; without one it cannot be bound.
- The Windows installer and the in-app updater are not ported. On Linux the updater reports
  that updates are unsupported, so a new build is a rebuild.
