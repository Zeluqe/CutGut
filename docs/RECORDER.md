# Instant-replay recorder ("Clips")

A ShadowPlay-style background recorder: while the recorder is enabled,
CutGut continuously buffers the last N seconds (default 60 s) of the screen
plus audio. Pressing the hotkey (default `Ctrl+Alt+F9`) saves the configured
number of seconds ending at the press (rounded to the half-second segment
boundary). Clips are filed under the game/app that was in the foreground
(or `Desktop`) and appear in the gallery.

## Architecture

- **Separate process, same binary.** `CutGut.exe --recorder <config.json>`
  runs the recorder with a hidden message-only window. The GUI owns it via
  `RecorderService` (`cutgut-gui/src/recorder_service.rs`): enabling Clips
  spawns the process, disabling terminates it (after any in-flight clip is
  finished). If the GUI exits, the recorder's stdin reaches EOF and it shuts
  down gracefully, so disabling/closing never leaves a stray recorder behind.
- **Video:** FFmpeg `ddagrab` (DXGI Desktop Duplication) → hardware encoder
  (NVENC/AMF/QSV, `libx264` only as a last resort). Frames never touch system
  RAM on the hardware path (`format=d3d11` straight into the encoder).
  Output streams over `pipe:1` into an in-RAM ring of half-second
  bundles with *continuous* timestamps
  (MPEG-TS for H.264; HLS-style fragmented MP4 for AV1, since TS cannot
  carry AV1). A clip is the last N closed segments stream-copied —
  byte-concatenated for TS, played through a generated HLS playlist for
  AV1 — so timestamps stay on an exact grid with no per-segment offsets.
  The default format is AV1 (~half the file size of H.264 at equal
  quality; auto bitrates 7/11/20 Mb/s at 30/60/120 fps vs 12/20/35 for
  H.264). The deep mux queue (`-max_muxing_queue_size 2048`) keeps the
  encoder from backpressuring `ddagrab`; no `-thread_queue_size` is placed
  before `ddagrab`, because FFmpeg 9.1 rejects it as an input option. The
  capture ffmpeg is deliberately **video-only**: audio
  pipes inside it used to stall frame delivery whenever an endpoint went
  idle, which cost the game FPS and bunched frames into bursts. The ring
  **survives session restarts**: segment numbering continues across
  respawns (`-start_number`/`-segment_start_number`, per-session AV1 init
  segments), and assembly splices over the restart (TS demuxer
  discontinuity repair / HLS playlist groups with fresh `EXT-X-MAP`s),
  so a watchdog/retarget/access-lost respawn no longer wipes the buffer.
  Respawn after a fast death backs off (3 s → 10 s → 30 s): inside an
  exclusive-fullscreen game Desktop Duplication dies instantly with
  `DXGI_ERROR_ACCESS_LOST` (0x887A0026) and no user-mode API can capture
  that mode without injecting into the game — the recorder waits it out
  instead of churning, keeping the pre-fullscreen buffer intact. Only a
  session that died in error loses its last segment from clips: a session
  killed by Desktop Duplication loss can leave a truncated,
  unstream-copyable tail. A session ended cleanly (monitor switch,
  Smart Idle Pause, stop) keeps its final bundle — the reader even
  seals the bundler's unsealed tail (< 0.5 s of TS packets) on a clean
  stop — so the last fraction of a second before an alt-tab is never
  cut from the clip.
- **Game-aware auto monitor lock and optional follow.** With the monitor
  setting on *auto*, capture starts on the initial foreground monitor and
  then locks onto the monitor of the first foreground **game** (a known
  game executable, a process in the `include` list, or a fullscreen /
  borderless window covering its monitor — browsers, Discord, Gemini,
  launchers and CutGut's own window are explicitly never games). A game
  game appearing on another monitor switches capture there after a short
  400 ms debounce and bypasses the 15 s non-game throttle; this also
  handles an initial desktop/browser session on monitor 2 followed by a
  game launched on monitor 1. The game monitor is remembered separately
  from temporary moves: with the native DXGI backend, clicking/focusing
  a non-game window on another monitor (Discord/browser/etc.) temporarily
  hot-switches the DXGI output after 2 s of uninterrupted foreground
  focus — even with classic Follow off — without touching
  `game_lock_monitor` or restarting FFmpeg; going
  back to the game on its locked monitor switches back after 400 ms. The
  hot-switch releases only `IDXGIOutputDuplication`, keeps the same D3D11
  device, QPC frame clock and FFmpeg `pipe:0` `-video_size` (a different
  monitor resolution is nearest-neighbour scaled/letterboxed into the
  fixed output frame; logs `DXGI: switching output X -> Y` and
  `DXGI: output switch recovered`). The legacy `ddagrab` path keeps the
  previous behavior: once game-locked, Alt-Tabbing to a browser/Discord/
  Gemini/CutGut window on another monitor does not move capture, so no
  restart gaps are created by clicking Discord. The opt-in follow option
  still follows non-game focus when no game lock is set in legacy mode:
  a window must remain on the same different monitor continuously for
  3 seconds before capture restarts there, with a 15 s switch throttle;
  brief Alt-Tabs cancel the debounce and CutGut's own windows never count
  as a reason to move. A specific monitor choice never moves. The
  foreground monitor is resolved in DXGI output numbering (the numbering
  `ddagrab` and the settings picker use) by matching the GDI device name
  (`\\.\DISPLAYn`), not by enumeration position, whose order differs
  between GDI and DXGI. CutGut's own window is also excluded from the
  foreground label history, so clips are never named `cutgut-gui` /
  `cutgut_game`.
- **Audio:** WASAPI event-driven capture threads accumulate one-second
  s16le PCM blocks in RAM (each stamped with the wall-clock time of its
  first sample), never into the video process and never onto disk. Every
  source stays its own track in the clip. Which sources exist is driven
  by the audio mode plus a live scan of WASAPI render sessions on the
  default output (process id + peak meter per session), re-run every
  housekeeping pass (5 s):
  - **per-app tracks** via **process loopback**
    (`VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK`, target process + its tree),
    titled with the process name. An app earns a track when it is on
    the always-capture list, is Discord with its toggle on, or is
    actually sounding (peak at/above the configurable threshold,
    default −45 dBFS) with auto-detect on — the focused app counts even
    with auto-detect off. A silent foreground app (e.g. an editor-over-
    browser setup) therefore no longer shadows the real sound source:
    the browser playing the video gets its own track instead. At most
    8 app tracks run at once (always-included first, then loudest);
    tracks stop when their app's session disappears. Excluded apps
    never get a track.
  - **system safety track** (default output loopback, titled
    `System output`) in `both` (default) and `system` modes — it
    contains everything audible, including excluded apps, so no sound
    is ever missed outright;
  - the chosen microphone as its own track, titled `Microphone`.

  Audio threads are owned by a process-lifetime manager in the
  recorder, not by the capture session: monitor switches and capture
  respawns no longer gap or restart them.
  
  WASAPI mix formats (float32, signed 16-bit and unsigned 8-bit) are
  converted to s16le on capture. Blocks are stamped with the wall-clock
  time of their first sample; idle endpoints are padded with silence and
  bursts more than 40 ms ahead of the clock are dropped, so a track neither
  drifts nor runs away. A reconnect starts a fresh block timeline on the
  same in-RAM deque.
- **Clip assembly** cuts each selected video bundle's audio over that
  bundle's own sealed wall-clock window (`SegmentTiming`;
  `clipcap::segment_windows`), rendering every role's blocks overlapping
  each window (silence-filled where a window has no surviving blocks) and
  concatenating the per-segment renders, so restart gaps in the ring are
  skipped rather than played and audio never drifts off its picture.
  The rendered tracks are encoded to AAC while the video is
  stream-copied. It writes
  `<ClipsDir>/<Label>/<label>_<timestamp>_<n>s.mkv` plus a
  `<clip>.cutgut.json` manifest (label, source exe, monitor, encoder,
  per-track titles). `explorer`/`[no foreground]` map to `Desktop`.
- **Clips-folder storage limit (gallery-side).** The GUI watches the
  recorder's clips folder against a budget (`recorder_clip_storage_limit_gb`,
  default 50 GB decimal) gated by the `recorder_clip_storage_limit_enabled`
  switch in Settings -> Clips: flipping it off disables the alert and the
  cleanup at once while remembering the budget for when it is switched
  back on (legacy files with `0` GB and no switch key read as off);
  `recorder_clip_storage_limit_action` = `warn` (default) or
  `auto_delete_oldest`, set next to the budget with a live usage readout
  ("no limit" while switched off); changing any of them needs no
  recorder restart). Usage is a
  filesystem snapshot of that folder alone (video + `.cutgut.json` sidecar
  sizes), refreshed at most every 5 s and immediately after each new clip,
  independently of whether the gallery is open — so enforcement also runs
  while the window is hidden in the tray. In `auto_delete_oldest` mode the
  GUI permanently deletes (video + sidecar, never via the Recycle Bin) the
  oldest unpinned clips until usage is back at or under the limit; pinned
  (favourite) clips and the clip open in the editor are never auto-deleted.
  In `warn` mode a crossing raises exactly one tray balloon (clicking it
  opens the app; the window is never raised or focused for it — a game may
  own the focus) and, once the window is actually open, a red alert modal
  showing usage vs limit with quick-pick checkbox lists of the largest and
  oldest clips (size + date, with a preview of how much space the selection
  frees). "Delete selected" permanently removes the ticked clips and
  refreshes the gallery; "Ignore" (also Esc/backdrop) silences the alert
  until usage grows another 5 GB or the app restarts. The limit covers
  only the recorder clips folder — imported clips elsewhere do not count.
- **Editor track choice:** multi-track clips probe every audio stream with
  its title. In the export panel each track gets a checkbox (game, Discord,
  microphone, …); the export maps only the checked tracks — stream-copied on
  the remux path, re-encoded with the full per-track bitrate otherwise; the
  plan reserves bytes for every selected track so the hard size limit still
  holds. The recorded file itself is never modified. The gallery
  preview panel works the same way (sum of the checked tracks) and its
  "Merge tracks" button bakes that mix into one track. The `System output`
  safety track contains *every* app summed, so it is ticked by default only
  on system-only clips; when the clip has per-app tracks it starts unticked
  in both panels — ticking it together with an app track would play that
  app's sound twice (once on its own track, once inside the mix).
- **Preview track choice:** the gallery preview mixes the selected tracks
  together (`amix`, summed live in the decode graph). The preview panel's
  per-track checkboxes switch the mix mid-playback through the same
  handover mechanism as a speed change; unchecking everything silences the
  preview. Single-track files preview exactly as before.

Pure planning logic (encoder choice, `ddagrab` arguments, segment ring
selection, labels, manifests) lives in `cutgut-rs/src/clipcap.rs` and is unit
tested. The process/engine glue lives in `cutgut-gui/src/recorder_engine/`
(`mod.rs` main loop/IPC/housekeeping, `video_capture.rs` ddagrab
supervision, `audio_capture.rs` WASAPI threads, `assembly.rs` clip
assembly) and `cutgut-gui/src/recorder_service.rs`.

## Hotkey and IPC

The recorder registers the hotkey with `RegisterHotKey` on its message
window — no keyboard hooks, no polling. Changing the binding in settings is
applied live over the line-delimited JSON IPC on the child's stdin/stdout:

- GUI → recorder: `{"cmd":"clip"}`, `{"cmd":"status"}`,
  `{"cmd":"shutdown"}`, `{"cmd":"set_hotkey","binding":"ctrl+alt+f9"}`
- recorder → GUI: `ready` (encoder, monitor), `buffering` (seconds saved),
  `clip_ready` (path), `warning`, `error`, `status`

Other settings (buffer length, FPS, monitor, audio mode, encoder, bitrate,
clips folder) restart the recorder process, which is the only way the
capture graph can change cleanly.

## Performance

- No polling loops anywhere: the engine waits on window messages, WASAPI
  event handles and process handles only. A 5 s housekeeping tick prunes
  old RAM bundles/blocks, re-reads the foreground window for the
  next clip's label, and runs the auto-monitor follow check. Between
  passes the thread blocks on the session event (no polling), and a
  pass is a few deque pops plus Win32 queries, so its cost is
  unmeasurable next to capture/encode and it does no per-frame work;
  the only expensive housekeeping-triggered event is a monitor-switch
  capture restart, throttled to at most once per 15 s.
- Encoding happens on the GPU (NVENC on RTX-class cards); measured recorder
  + FFmpeg CPU during 1080p60 capture is roughly 14% of one core (≈0.7% of a
  20-thread system), and the frame cost is the encoder's fixed-function cost,
  not game CPU time.
- Audio threads block on WASAPI events and wake only to keep their PCM
  timeline advancing while an endpoint is idle.

## Anti-cheat compatibility

The recorder is deliberately boring from an anti-cheat's point of view. It
uses only documented, user-mode Windows APIs, in its own process:

| API | Purpose |
| --- | --- |
| `RegisterHotKey` | global clip hotkey |
| DXGI Desktop Duplication (`ddagrab`) | screen capture — the same mechanism OBS and ShareX use |
| WASAPI loopback / process loopback | per-application audio capture |
| ordinary file I/O | assembled clips, manifests, logs (same machine, same user); the replay buffer itself is RAM-only and writes nothing while recording |

It never does any of the following: inject code into other processes, hook
Present/DXGI functions, install drivers, read other processes' memory,
attach debuggers, create overlays inside games, or require elevation. System
processes (the recorder itself, `explorer`, `dwm`, …) are excluded from
foreground labelling and from audio targeting. If Desktop Duplication is
blocked (e.g. by a protected fullscreen path), the recorder reports it and
stays off instead of trying to bypass anything.

During development the recorder was never pointed at games protected by
kernel anti-cheats (Vanguard, EAC, BattlEye, VAC titles were not used for
testing).

## Known limitations (v1)

- Per-app audio tracks follow live WASAPI sessions (auto-detect,
  the always/never lists and Discord are re-evaluated every 5 s), but
  the *set of base tracks* (system safety mix, chosen microphone) and
  the mode/threshold/lists themselves are recorder-start settings:
  changing them in the GUI restarts the recorder.
- The replay buffer is entirely in RAM: the capture FFmpeg streams to a
  pipe (`pipe:1` — fragmented MP4 for AV1/HEVC, MPEG-TS for H.264) and a
  reader thread seals ~0.5 s bundles into a deque, each paired with its
  fMP4 session header (`ftyp`+`moov`) or cut at TS packet boundaries,
  pruning bundles older than the clip length (+5 s grace) as new ones
  arrive, with a hard 512 MiB ceiling on the video bundles on top of the
  time window (oldest bundles drop first — the take is always the newest
  footage; WASAPI tracks keep matching one-second PCM blocks in RAM,
  pruned by the same age cutoff). Recording therefore performs zero disk writes (0 B/s in Resource
  Monitor). Clip assembly keeps it that way too: the final mux runs as
  a below-normal-priority FFmpeg (very-low I/O priority) fed directly
  from RAM — H.264 and single-session AV1/HEVC stream through named
  pipes/stdin as one continuous buffer, each audio track renders its
  PCM blocks straight into its pipe, and video is always `-c:v copy`.
  Only a multi-session AV1/HEVC splice materialises anything (one
  chunk file per session plus a playlist in a transient `assemble-*`
  scratch dir under `%APPDATA%\CutGut`, removed right after the mux),
  because the HLS demuxer resolves playlist URIs against the playlist
  directory and never reaches a pipe path.
  The whole buffer is dropped on shutdown or a codec-family switch.
  With **Record only in games** on, the capture session does not even
  start while the bare desktop is focused — housekeeping launches it
  automatically once a game/app window takes the foreground.
- **Smart Idle Pause** (on by default): a 100 ms detector watches for
  activity — input within 15 s, a game/app in the foreground, or
  audible audio (render sessions or the chosen mic peaking at/above
  −50 dBFS, scanned every 500 ms). After 15 s without any of it — or
  when the Windows session locks — the capture FFmpeg stops so the
  GPU can drop to idle, while the RAM buffer (512 MB hard ceiling on
  top of the time window) is kept untouched. Any activity — a mouse
  move, a voice on Discord, speaking into the mic — wakes capture at
  full target FPS within a tick or two, and the new session's bundles
  splice onto the buffered footage (the pre-pause session's final
  bundle is dropped and each picked bundle's wall-clock window skips
  the sleep gap). Voice calls and app audio therefore keep recording
  alive with no input at all. Disable it with **Pause recording when
  idle** in the Clips settings.
- Audio is anchored per bundle, not per clip. The reader thread seals
  each bundle's wall-clock span (`SegmentTiming`) the moment it completes
  on the pipe, and clip assembly cuts every track's audio per selected
  bundle window (`clipcap::segment_windows`), skipping the wall-clock
  gaps a session restart leaves in the buffer instead of playing them —
  a window with no surviving blocks renders as silence, so audio stays
  glued to the video bundle it was cut for across respawns, with no A/V
  offset after a splice. Device reconnects still leave a short silent
  gap inside their blocks instead of stretching/drifting.
- Every session codes at one buffer resolution: the first capturing
  session's monitor size anchors the target, and a later session on a
  differently sized monitor (auto-follow across a 1440p + 1080p pair)
  scales to it before encoding, so a clip never splices two coded
  sizes together (players like Discord and the editor preview break
  on mid-stream resolution changes). The anchor resets when the ring
  is cleared; if a session's monitor size could not be read at all,
  assembly detects the mixed sizes in the picked range and
  re-encodes that clip scaled to its first bundle's size instead.
- With `dup_frames=1`, a completely static desktop still produces frames at
  the configured FPS (duplicated pictures), so the replay buffer fills evenly
  whether the screen changes or not.
- **Experimental native DXGI capture (Etap 2 prototype).** Set
  `CUTGUT_CAPTURE_BACKEND=dxgi` (also accepts `native`) before launching
  CutGut to replace the `ddagrab` input with `dxgi_capture`: a Rust thread
  owns `ID3D11Device` + `IDXGIOutputDuplication` for the selected
  `output_idx`, copies each acquired frame into its own staging texture
  **before** `ReleaseFrame()`, and writes raw BGRA frames to FFmpeg's
  stdin (`-f rawvideo -pixel_format bgra -video_size WxH -framerate N -i
  pipe:0`). On `DXGI_ERROR_ACCESS_LOST` only the duplication object is
  released (not the D3D11 device) and recreated with 50 / 100 / 200 / 500 ms
  backoff while the last valid frame is repeated at the target FPS and the
  QPC frame clock stays anchored, so Alt-Tab no longer kills/restarts the
  capture FFmpeg and clips do not log `restart gap(s) skipped` from those
  events. Logs: `DXGI: ACCESS_LOST detected`, `DXGI: duplication recovered`.
  Unset the variable or set `CUTGUT_CAPTURE_BACKEND=ddagrab` to compare
  against the existing zero-copy `ddagrab` path; if native initialization
  fails the session logs a warning and falls back to `ddagrab` automatically.

## Orphaned capture processes

If the recorder process dies without its graceful teardown (crash,
force-kill), its capture FFmpeg can survive as an orphan: it still
holds a DXGI duplication session, so every new capture then dies
instantly ("Too many open duplication sessions" / "Device or resource
busy"). (Its pipe output goes nowhere once the recorder is gone.)
Three layers prevent that:

- capture FFmpeg processes are assigned to a job object with
  `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` where the OS allows setting it,
  so they die with the recorder even on force-kill;
- at startup the recorder sweeps for leftover capture FFmpeg processes
  (ffmpeg image whose command line contains `ddagrab` or `rawvideo` and this
  ring's path — carried as the `recorder_ring_dir=` global-metadata marker,
  since the stream itself now goes to a pipe) from previous
  incarnations and terminates them before clearing the ring;
- clip assembly drops bundles whose session header (`ftyp`+`moov`)
  never arrived, degrading to a shorter clip instead of failing outright.

## Files and logs

- Config snapshot: `%APPDATA%\CutGut\recorder-config.json`
- Engine log: `%APPDATA%\CutGut\logs\cutgut-<date>.log` (category `[recorder]`)
- Capture FFmpeg stderr: `%APPDATA%\CutGut\recorder-ffmpeg.log`
- Recorder process stderr: `%APPDATA%\CutGut\recorder.log`
- Settings keys: `recorder_*` in `%APPDATA%\CutGut\settings.ini`

## Testing

- `cargo test --workspace` — planning logic, segment ring, encoder and
  track-selection argument tests (`cutgut-rs`) plus settings
  round-trip/clamping, recorder-engine and clips-folder storage-limit
  tests (auto-delete plan, alert silence window, largest/oldest lists,
  clip+sidecar deletion) (`cutgut-gui`).
- Manual smoke: run `CutGut.exe --recorder <config.json>`, send
  `{"cmd":"clip"}` on stdin, verify `clip_ready` and the resulting file with
  `ffprobe` (video stream, one AAC track per audio source, titles intact).
  While recording, the ring dir must stay empty and Resource Monitor
  must show 0 B/s disk writes for the recorder; during the clip mux the
  assembly FFmpeg must sit at below-normal priority (16384) while the
  capture FFmpeg stays at normal (32), and an `assemble-*` scratch dir
  appears only for a multi-session AV1/HEVC splice.
- Native DXGI backend smoke: launch with `CUTGUT_CAPTURE_BACKEND=dxgi`, check
  the recorder log for `capture backend: native DXGI Desktop Duplication` and
  the ffmpeg command line with `-f rawvideo` / `pipe:0`, play Overwatch for
  FPS/1% lows comparison, then run 30 Alt-Tabs and verify the log shows
  `DXGI: ACCESS_LOST detected` followed by `DXGI: duplication recovered`
  without the capture FFmpeg being respawned (no `restart gap(s) skipped` in
  the clip assembly log for those events).
