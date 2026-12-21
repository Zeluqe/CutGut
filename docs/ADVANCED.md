# Advanced documentation

## Documentation

- [Download and installation](INSTALL.md)
- [Technologies](TECHNOLOGIES.md)
- [Building from source](BUILDING.md)
- [Export quality and hard limit](EXPORT_QUALITY_AND_HARD_LIMIT.md)
- [Recorder](RECORDER.md)

## About

CutGut is a solo project built around something I wanted to use myself. It's still evolving, and I'm making it better with every update.

## Features

- **Find your clips easily** – recordings are grouped by game, with thumbnails, search and favourites. No more digging through folders and trying to remember filenames.
- **Cut out the good parts** – trim your recordings and fine-tune the start and end down to individual frames.
- **Get the right format** – crop your clips for TikTok, YouTube Shorts, Instagram or wherever you want to share them.
- **Keep files under a size limit** – make your clips fit Discord's 20 MB limit or any other target you choose.
- **Save moments you almost missed** – use Instant Replay to save the last few seconds of gameplay with a shortcut.
- **Control your audio** – adjust individual audio tracks, mute what you don't need or mix everything together.

## What it does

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

## Gallery

The gallery scans `Videos\NVIDIA` (or any folders you add), groups clips by game and caches
thumbnails. Storage is attributed per game, so it is easy to see what is actually eating
the drive before deleting anything.

![CutGut gallery](screenshots/gallery.png)

The clip preview steps one frame at a time (`,` `.` `[` `]`, Shift+←/→, `Home`/`End`), shows
a `2×`/`0.5×` badge while the picture is held down, and always animates its way out: the
picture flies back into its card, or shrinks in place when that card is scrolled away.
Deleting the clip being watched keeps the preview open on its neighbour, and *Edit in
CutGut* opens the editor immediately instead of animating back to the grid first.

![Clip preview with the audio track mixer](screenshots/preview.png)

<details>
<summary>More screenshots</summary>

![Clips recorder](screenshots/clips.png)

![Settings](screenshots/settings.png)

</details>

## Running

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

## FFmpeg

[FFmpeg](https://ffmpeg.org/) with `ffmpeg.exe` and `ffprobe.exe` in `PATH`, or both files
next to `CutGut.exe`. The build does not bundle FFmpeg; the first-run dialog can download it
into `%APPDATA%\CutGut\ffmpeg\bin`.

## CLI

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

## How the size limit works

The target is converted to bytes, audio and container overhead are subtracted, and the rest
becomes the video bitrate. The plan also caps bits per pixel, because a 500 MB limit on a
five-second clip would otherwise ask NVENC for a gigabit per second. After encoding, the file
is measured and the whole thing is retried with a corrected plan if needed. The GUI export
unit setting supports MB (1000) and MiB (1024), defaulting to MB; CLI `--target` remains decimal MB.

The full write-up, including measured VMAF numbers for AV1/HEVC/H.264 and the reasoning
behind the 2% H.264/HEVC and 3% AV1 safety margins, is in
[docs/EXPORT_QUALITY_AND_HARD_LIMIT.md](EXPORT_QUALITY_AND_HARD_LIMIT.md).

## Known limitations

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

## Credits

Fonts are Geist and Geist Mono, both under the SIL Open Font License.
Game icons are display-sized copies of official artwork; sources and owners are listed in
[cutgut-gui/assets/games/SOURCES.md](../cutgut-gui/assets/games/SOURCES.md). Encoding is done by
[FFmpeg](https://ffmpeg.org/).

## License

MIT. See [LICENSE](../LICENSE).
