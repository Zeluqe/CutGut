# Changelog

The Python/Tkinter prototype that came before this is gone from the tree, so the log starts
with the native Rust version.

## How versions are named

Releases use `vMAJOR.MINOR.PATCH-YYYY.MM.DD` (this release is `v0.4.5`). The app shows
the short `MAJOR.MINOR.PATCH` part, and the date is the day the build was made. Every entry
below is grouped by what actually changed: **New features**, **Fixes**, **GUI**, **Docs** and
**Internal**. A release that only fixes bugs still gets a patch bump; a new feature or a
visible GUI change bumps the minor version.

## 0.4.5 — 2026-12-26

### New features

- `dxgi_hw` is the default NVIDIA GPU-to-GPU backend with automatic fallback to `ddagrab`, including startup and NVENC/SDK failure handling.

### Fixes

- Removed repeated `auto monitor` cancellation messages when no switch was pending.
- Added bounded `ACCESS_LOST` recovery backoff and one recovery summary instead of repetitive retry logging.
- Windows CI provisions the verified FFmpeg SDK and LLVM; installer and portable packages include the required NVIDIA runtime DLLs and license/source notices.
- Removed the standalone `tools/dxgi-nvenc-poc` prototype.

## 0.4.4 — 2026-12-22

### Fixes

- Fixed Windows HEVC stats escaping, 10-bit SDR CPU two-pass pixel format, mix normalization, `No limit` persistence, silent update restart and sub-millisecond seeking.

## 0.4.3 — 2026-12-22

### New features

- Added a native Linux port for Wayland/KDE Plasma, including VA-API export and a Linux release package.
- Added the **System** settings tab for thumbnail cache, GPU texture budget, gallery workers and diagnostics.
- Added MP4 `faststart` and clearer decimal `MB` / binary `MiB` export limits.

### Fixes

- Tightened export size-limit retries and fixed audio track handling, recorder assembly, reveal paths and MP4 recording.
- Reduced unnecessary gallery disk writes and improved cache cleanup.
- Polished export progress, danger actions and settings tooltips.

### Internal

- Updated release metadata and CI packaging for Windows and Linux.

## 0.4.2

### New features

- **Gallery filters and custom tags:** search by name, game/folder chips, a
  favorites toggle and a multi-select tag filter, all case-insensitive, with a
  result counter, an empty state and "Clear filters". Tags can be added or
  removed per clip (or for a marked set) from the card menu and the selection
  bar.
- **"Move to…" and multi-select moves:** a destination picker lists the
  subfolders of the gallery/clips roots and can create a new one (validated
  against Windows naming rules). Ctrl+click, Shift+click and Ctrl+A mark clips
  for a bulk move or tag action; internal drag and drop stays out of the way of
  the existing drag-out to other apps.
- **Shared clip metadata:** favorites and tags now live together in
  `clip_meta.json`, keyed by paths relative to the clips/gallery roots so moving
  the whole folder keeps them. Clips outside every root keep an absolute
  fallback key, and the old `gallery.txt` favorites are migrated automatically
  without deleting the original file.
- Save frame as PNG in Gallery preview, reusing the editor helper.
- Edited clips detection via `cutgut:edited` container metadata with cached ffprobe result.
- Hide the Edited clips tab when there are no edited clips.

### GUI

- Unified editor button styling and aligned Export / Audio Tracks columns.
- Rebuilt Settings -> Clips layout with STORAGE section, status bar, disk usage progress bar and pinned actions.

### Fixes

- Auto-delete no longer removes favorite clips; warns when only favorites exceed the limit.
  The protection reads favorites from the shared `clip_meta.json` as well as the old
  `gallery.txt`.
- Moving a clip releases the preview decoder first, retries the Windows file
  lock, carries the `.cutgut.json` sidecar along, falls back to copy + delete
  across volumes, and renames collisions (`name (2).mp4` /
  `name (2).cutgut.json`) instead of overwriting. Favorites, tags, duration
  cache, thumbnails, the `cutgut:edited` cache and the selection all follow the
  new path.

### Internal

- Unit tests for the filter predicate, relative-path metadata migration,
  favorites/tags/cache after a move (sidecar included) and name collisions.


## 0.3.0 — 2026-12-15

### New features

- **Instant-Replay Recorder ("Clips"):** Background ShadowPlay-style screen and audio
  buffer powered by DXGI Desktop Duplication (`ddagrab`) and WASAPI, with global hotkey
  support, auto-monitor focus tracking, and per-application audio tracks (game, Discord,
  microphone, system mix).
- **Per-Track Audio Mixer (Preview & Export):** Individual volume sliders (0–200%), mute
  toggles, and source icons in both the Gallery preview popover and the Editor export
  panel, supporting both single-track stereo mixing and multi-track output in FFmpeg.
- **System Tray & Windows Autostart:** Minimize/close to system tray, single-instance
  handling, optional Windows startup launch (`--autostart` hidden to tray), and automatic
  pause on window minimize.
- **Native App Icons:** Automatic extraction and disk caching of `.exe` icons for
  non-Steam apps and games, prioritized alongside built-in game artwork.
- **Gallery Keyboard Navigation:** Arrow-key, Home/End, and Enter/Space navigation across
  clip grids.
- **In-App Updater & FFmpeg Setup:** Built-in release update checker and pinned FFmpeg
  download with SHA-256 verification.

### GUI

- **UI & Visual Polish:** Unified thin slider style across seekbars, volume controls, and
  mixers; redesigned borderless switches, dropdowns, keycaps, and bottom-right toast
  notifications; compacted Editor layout into a two-column Export / Audio Tracks view.

### Fixes

- **Recorder A/V Sync:** Anchored audio assembly to per-segment wall-clock timestamps so
  session restarts or fullscreen Alt-Tab gaps are skipped instead of shifting audio ahead
  of video.
- **Background Resource Usage:** Eliminated idle tray polling, paused animated backgrounds
  and 1 ms timer resolution when inactive/minimized, debounced duration cache writes, and
  switched gallery textures to a byte-budgeted LRU cache with partial scrub atlas updates.
- **Media & Process Hardening:** Added bounded image decoding limits, symlink/junction
  cycle protection during folder scans, log size rotation, and capped process output
  readers.

### Internal

- **Codebase Modularization:** Split monolithic `app.rs`, `gallery.rs`, and settings views
  into focused submodules under `cutgut-gui/src/`.

## 0.2.1 — 2026-11-22

### Internal

- Re-encoded the 26 animated background loops from 1920x1080 to 960x540 (VP9, CRF 36). They
  are still embedded, so animated backgrounds work offline, but the motion assets went from
  136 MB to 12 MB and the release executable from 189 MB to about 57 MB. The UI already draws
  the loops at 960x540 behind the background veil, so the visible result is the same.
- Built-in motion now uses the same 960x540 path as custom backgrounds, which also cuts the
  per-frame upload to the UI.

## 0.2.0 — 2026-11-22

### Fixes

- Frame stepping with `,` / `.` no longer flashes a cached frame that can be up to a fifth of
  a second away. The editor keeps the current picture until the exact frame arrives, and a
  decode that was superseded by the next step is dropped instead of shown.

### Docs

- New English screenshots of the gallery, editor, export panel and settings.
- The technical export document is now in English, with a Polish version next to it. The
  LaTeX formulas that GitHub rendered as `'_' allowed only in math mode` were replaced with
  plain code blocks.
- README explains that CutGut is built around NVIDIA's built-in `Videos\NVIDIA` recordings and
  Discord's free 20 MB limit.
- Engine README translated to English.

### GUI

- English is the default interface language. Existing installs that already saved `lang=pl`
  stay Polish; a fresh install starts in English.

## 0.1.0 — 2026-11-22

First tagged build of the Rust app.

### New features

- Native editor: frame-accurate IN/OUT, timeline with real frames, zoom, frame stepping,
  scrubbing and a 9:16 / 1:1 / 16:9 crop overlay.
- Export panel with H.264, HEVC and AV1, NVENC/AMF/CPU selection, MP4/MKV/M4A/Opus/MP3 output,
  a live quality estimate and a PNG frame snapshot.
- Hard size limit in decimal megabytes. The result is measured after encoding and re-planned
  up to three times if it does not fit.
- Hardware encoder detection by encoding a real frame, with a clear fallback to CPU.
- Gallery grouped by game with cached thumbnails, search, favourites, multi-select, clip info,
  rename/delete/import and a storage breakdown per game.
- CLI (`cutgut probe|engines|plan|encode|audio|thumb|filmstrip|gallery|cleanup`) built on the
  same engine as the GUI.
- Polish and English interface, light and dark themes, settings stored in `%APPDATA%\CutGut`.

### Fixes

- A cut that missed the nearest keyframe could produce a file with extra seconds at the end.
- Failed exports left FFmpeg processes running.
- Non-ASCII paths could panic the stderr tail reader when the character limit landed inside a
  multi-byte character.
- The background playback test no longer fails on Windows when the decoder still holds the
  file open at cleanup time.
- The release no longer tries to upload `CutGut.exe` and `cutgut.exe` as two assets that
  collide case-insensitively. The CLI ships as `cutgut-cli.zip`.

### GUI

- Cuts that only need a container change are remuxed instead of re-encoded. A remux that cannot
  hit the requested cut is upgraded to an exact re-encode.
- HDR (PQ/HLG) is tonemapped to SDR and tagged as bt709 instead of being passed through with
  washed-out colours.
- 5.1 audio is downmixed to stereo at the planned bitrate.
- Rotation metadata is applied to the preview, the crop box and the bitrate plan.
- The video bitrate is capped at a sane bits-per-pixel value so very large limits do not ask
  the hardware encoder for an impossible stream.
