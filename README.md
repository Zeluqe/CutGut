# CutGut
**A simpler way to find, edit and share your gameplay clips.**

Available for Windows 10/11, with a native Linux port for Wayland / KDE Plasma.

[![License: MIT](https://img.shields.io/badge/license-MIT-8a8a8a.svg)](LICENSE)
[![Platform: Windows](https://img.shields.io/badge/platform-Windows-8a8a8a.svg)](https://github.com/Zeluqe/CutGut)
[![Platform: Linux](https://img.shields.io/badge/platform-Linux-8a8a8a.svg)](#linux-port)

CutGut helps you turn your gameplay recordings into clips worth sharing. Find the recording you're looking for, trim the parts you don't need, crop it for your favourite platform and export it in just a few clicks.

Need to send a clip on Discord but it's too big? Just set a file size limit and CutGut takes care of the rest. No guessing settings, no jumping between apps, and no exporting the same clip five times.

I started building CutGut because editing my own gameplay clips was getting annoying. I'd find a recording, open another app to trim it, try to shrink it, check the file size, and repeat the whole process when it didn't fit. I wanted something that handled all of that in one place.

So I made it.

![CutGut editor](docs/screenshots/editor.png)

## What can you do with CutGut?
- **Find your clips easily** – recordings are grouped by game, with thumbnails, search and favourites. No more digging through folders and trying to remember filenames.
- **Cut out the good parts** – trim your recordings and fine-tune the start and end down to individual frames.
- **Get the right format** – crop your clips for TikTok, YouTube Shorts, Instagram or wherever you want to share them.
- **Keep files under a size limit** – make your clips fit Discord's 20 MB limit or any other target you choose.
- **Save moments you almost missed** – use Instant Replay to save the last few seconds of gameplay with a shortcut.
- **Control your audio** – adjust individual audio tracks, mute what you don't need or mix everything together.

CutGut is a solo project built around something I wanted to use myself. It's still evolving, and I'm making it better with every update.

## Download and installation

- **[Setup](https://github.com/Zeluqe/CutGut/releases/latest)** (`CutGut-Setup-<version>.exe`) – standard installation for Windows.
- **[Portable](https://github.com/Zeluqe/CutGut/releases/latest)** (`CutGut.exe`) – run without installing.
- **CLI** (`cutgut-cli.zip`) – command-line version for scripts and terminal use.

Download them from the [latest release](https://github.com/Zeluqe/CutGut/releases/latest), or build it below.

On Linux, you currently need to build CutGut from source; the `v0.4.2` release does not include a ready Linux package yet.

The setup is per-user and does not need administrator rights. It installs into
`%LOCALAPPDATA%\CutGut`, adds a Start menu shortcut, optionally a desktop shortcut, and an
uninstaller. The portable executable works the same way without the shortcut or uninstaller.

Run the setup, or extract the portable `CutGut.exe` and run it.

## Requirements

CutGut supports Windows 10/11. Linux-specific requirements are in [Linux port](#linux-port).

- Windows 10 or 11 (the app uses `waveOut`, OLE drag-out and `%APPDATA%`).
- CutGut needs [FFmpeg](https://ffmpeg.org/) to process videos. Don't have it installed? You can download it directly from the app on first launch.
- For hardware encoding: a current NVIDIA or AMD driver. AV1 hardware encoding needs an
  RTX 40-series / RDNA 3 card or newer; older GPUs fall back to CPU.

## Linux port

> **CutGut supports Windows 10/11 and has a native Linux port** for Wayland / KDE Plasma.
> The project is developed in [Zeluqe/CutGut](https://github.com/Zeluqe/CutGut).
> [Linux port](#linux-port) lists Linux-specific behavior; Windows and advanced technical
> documentation is below.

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

## Technologies

- **Rust** — the application and its reusable engine.
- **eframe / egui** — the native interface.
- **FFmpeg** — media probing, encoding and export.
- **Windows APIs** — capture, audio, tray and drag-out integration.
- **Linux** — Wayland / KDE Plasma, gpu-screen-recorder, XDG portals, ksni and VA-API.

## Building from source

Rust stable with the MSVC toolchain is enough. The build script embeds the icon and
version info, so the Windows SDK has to be present; FFmpeg is only needed at runtime.

```bat
cargo build --release --manifest-path cutgut-gui\Cargo.toml
copy cutgut-gui\target\release\cutgut-gui.exe CutGut.exe
```

The engine and CLI are a separate crate:

```bat
cargo build --release --manifest-path cutgut-rs\Cargo.toml
cutgut-rs\target\release\cutgut.exe --help
```

Tests use a real FFmpeg. The export tests cut a short generated clip, check that the cut
starts and ends where it should and that the result stays under the byte limit:

```bat
cargo test --manifest-path cutgut-rs\Cargo.toml
cargo test --manifest-path cutgut-gui\Cargo.toml
```

The same checks run on `windows-latest` in GitHub Actions on every push.

## Advanced documentation

### What it does

The Windows version of CutGut is built around NVIDIA's built-in recordings. NVIDIA writes every match
into `Videos\NVIDIA` with a timestamp for a name; CutGut opens that folder, groups the clips
by game and puts the one you remember in front of you instead of making you dig through
Explorer. Trim it, crop it, choose Discord's free 20 MB limit, and the export lands under
that limit — ready to send to friends.

Under the hood it calculates the bitrate, encodes with FFmpeg, checks the result and re-plans
if the file overshoots. It does not rely on "roughly 20 MB".

- **Trim with frame-accurate IN/OUT points.** The timeline shows real frames from the clip,
  and `,` / `.` move one frame at a time.
- **Crop for where the clip is going.** 9:16 for Shorts/TikTok, 1:1 for feeds, 16:9 for
  YouTube, or keep the original frame. Rotation metadata from phone recordings is respected.
- **A hard size limit.** The target is a real byte budget (`20 MB = 20 000 000 bytes`), not
  "roughly 20 MB". The encoded file is verified and re-encoded with a new plan if it overshoots.
- **H.264, HEVC and AV1.** NVENC or AMF when the GPU supports it, CPU otherwise. Encoder
  support is checked by actually encoding a frame, not by parsing `ffmpeg -encoders`.
- **Remux before re-encode.** If the clip already fits and only needs a container change,
  it is copied instead of encoded again. If a cut misses the nearest keyframe, the export
  falls back to an exact re-encode rather than returning a file with extra seconds.
- **A gallery instead of a file picker.** Clips from your recordings folder are grouped by
  game, with thumbnails, search, favourites, multi-select and a storage breakdown. Useful
  when you remember the match, not the filename.
- **Instant-replay Clips.** A background recorder keeps the last few seconds of screen and
  audio, and a global hotkey saves them to the gallery. Game, Discord, microphone and system
  mix are recorded as separate audio tracks.
- **Per-track audio mixer.** Each track has its own volume (0–200%) and mute, in the clip
  preview and in the export panel. Mix them into one track or keep them separate.
- **Tray and autostart.** CutGut can minimise or close to the system tray and start with the
  session.

### Gallery

The gallery scans `Videos\NVIDIA` (or any folders you add), groups clips by game and caches
thumbnails. Storage is attributed per game, so it is easy to see what is actually eating
the drive before deleting anything.

![CutGut gallery](docs/screenshots/gallery.png)

The clip preview steps one frame at a time (`,` `.` `[` `]`, Shift+←/→, `Home`/`End`), shows
a `2×`/`0.5×` badge while the picture is held down, and always animates its way out: the
picture flies back into its card, or shrinks in place when that card is scrolled away.
Deleting the clip being watched keeps the preview open on its neighbour, and *Edit in
CutGut* opens the editor immediately instead of animating back to the grid first.

![Clip preview with the audio track mixer](docs/screenshots/preview.png)

<details>
<summary>More screenshots</summary>

![Clips recorder](docs/screenshots/clips.png)

![Settings](docs/screenshots/settings.png)

</details>

### Running

1. Run the setup, or put the portable `CutGut.exe` anywhere you like.
2. Put `ffmpeg.exe` and `ffprobe.exe` in `PATH`, next to `CutGut.exe`, or accept the download
   offered on first launch.

The app checks the GitHub release feed at startup. When a newer build exists, **Download &
restart** fetches the release and replaces the running copy. An installer runs silently and
lands in the same folder, so the Start menu shortcut keeps pointing at the new build. When a
release only ships a portable `CutGut.exe`, it replaces the running file in place (the previous
build stays as `CutGut.exe.old`) and the app starts again — which means the Start menu shortcut
always opens the newest version. If the swap is not possible (no write access, a broken
download), the window shows the downloaded file and the reason, so it can be finished by hand.

Settings and logs live in `%APPDATA%\CutGut`. Logs are written to
`%APPDATA%\CutGut\logs` and the app has a button that opens that folder after a failed export.

### FFmpeg

[FFmpeg](https://ffmpeg.org/) with `ffmpeg.exe` and `ffprobe.exe` in `PATH`, or both files
next to `CutGut.exe`. The build does not bundle FFmpeg; the first-run dialog can download it
into `%APPDATA%\CutGut\ffmpeg\bin`.

### CLI

The GUI is built on the same engine, and the engine is usable on its own:

```bat
cutgut probe gameplay.mp4
cutgut engines
cutgut plan gameplay.mp4 --start 10 --end 40 --target 20 --codec av1
cutgut encode gameplay.mp4 --out out.mp4 --start 10 --end 40 --target 20 --codec av1 --gpu
cutgut audio gameplay.mp4 --out out.m4a --format m4a
cutgut gallery "%USERPROFILE%\Videos\NVIDIA"
```

Common options: `--start`, `--end`, `--target` (MB), `--codec h264|hevc|av1`,
`--speed hq|fast|balanced`, `--cpu` / `--gpu`, `--crop original|16:9|9:16|1:1`,
`--lang pl|en`, `--quiet`.

### How the size limit works

The target is converted to bytes, audio and container overhead are subtracted, and the rest
becomes the video bitrate. The plan also caps bits per pixel, because a 500 MB limit on a
five-second clip would otherwise ask NVENC for a gigabit per second. After encoding, the file
is measured and the whole thing is retried with a corrected plan if needed. The GUI export
unit setting supports MB (1000) and MiB (1024), defaulting to MB; CLI `--target` remains decimal MB.

The full write-up, including measured VMAF numbers for AV1/HEVC/H.264 and the reasoning
behind the 2% H.264/HEVC and 3% AV1 safety margins, is in
[docs/EXPORT_QUALITY_AND_HARD_LIMIT.md](docs/EXPORT_QUALITY_AND_HARD_LIMIT.md).

### Known limitations

- CutGut supports Windows 10/11 and has a native Linux port for Wayland / KDE Plasma. macOS is not
  supported.
- The installer and executables are not code-signed, so Windows SmartScreen may ask for confirmation
  the first time you run them. Updates are installer-based: the installer updates silently, while the
  portable version replaces its own `.exe` in place.
- The interface and documentation are available in English and Polish; English is the default.
- The first scan of a large gallery takes a while because every thumbnail is generated. Later
  runs use the thumbnail cache in `temp\gallery_cache` next to the executable.
- The executable itself is lean (~11 MB); the five dark background themes (still +
  animated loop each) ship as plain files in an `assets/backgrounds` folder beside it.
  Without that folder the app simply falls back to the flat Default look. The loops are
  960x540 and are drawn behind a veil.
- AV1 on CPU is slow. It is the best option for a tight size limit, but a two-minute clip can
  take a few minutes to encode.

### Credits

Fonts are Geist and Geist Mono, both under the SIL Open Font License.
Game icons are display-sized copies of official artwork; sources and owners are listed in
[cutgut-gui/assets/games/SOURCES.md](cutgut-gui/assets/games/SOURCES.md). Encoding is done by
[FFmpeg](https://ffmpeg.org/).

### License

MIT. See [LICENSE](LICENSE).
