# Compatibility inquiry: CutGut instant-replay recorder vs. Vanguard

Ready-to-send message for Riot Support. (Development notes live in
`docs/RECORDER.md`; this file is only the outward-facing text.)

---

Subject: Vanguard compatibility question — open-source screen recorder using only DXGI Desktop Duplication and WASAPI (no injection, no hooks)

Hello Riot Support,

I am the developer of CutGut, a free, open-source video editor for Windows
(source code-wise a standard user-mode Rust application). I am writing to ask
whether a specific feature of the application is compatible with Vanguard,
and to disclose exactly how it works so you can judge it yourselves.

The feature is an "instant replay" background recorder, similar in purpose
to NVIDIA ShadowPlay / AMD ReLive / OBS replay buffer: while enabled, the
app continuously records the desktop into a rolling buffer, and pressing a
user-configured hotkey saves the last 60 seconds as a video clip. It is
meant to be used while playing games, including VALORANT, which is why I
want to make sure it cannot trigger a false flag.

**How it captures video**

- It uses DXGI Desktop Duplication (OutputDuplication) through FFmpeg's
  `ddagrab` filter — the same operating-system mechanism used by OBS Studio,
  ShareX and the Windows Game Bar. It duplicates the final composed desktop
  image; it does not hook, intercept or modify any game rendering calls.
- Frames are encoded on the GPU (NVIDIA NVENC). No frame is ever injected
  into, or taken from, the game's process.

**How it captures audio**

- WASAPI loopback recording of the default output device, and WASAPI
  *process loopback* (`VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK`) to capture a
  single application's audio (the game, or Discord) as a separate track,
  plus the microphone via the normal WASAPI capture endpoint.
- These are documented, user-mode Windows audio APIs. Audio is captured from
  the Windows audio engine, not from the target process.

**The hotkey**

- `RegisterHotKey` on a hidden window in the recorder's own process. No
  keyboard hooks of any kind (`WH_KEYBOARD_LL` etc. are not used).

**What the recorder explicitly never does**

- No code injection or DLL loading into any other process
- No hooks on DirectX/DXGI/Vulkan present paths or any game functions
- No kernel driver of any kind; nothing is installed
- No reading or writing of other processes' memory
- No debugger attachment, no process handles opened on games beyond the
  process ID passed to the Windows process-loopback audio API
- No in-game overlay
- No elevation / administrator rights required or requested
- System processes (explorer, dwm, the recorder itself) are excluded from
  targeting by design

Architecturally it is a separate, ordinary user-mode process
(`CutGut.exe --recorder`) that the user can stop at any time with a toggle in
the settings; stopping it terminates the process completely. Its behavior
can be verified by reading the source (recorder engine in
`cutgut-gui/src/recorder_engine.rs`, capture planning in
`cutgut-rs/src/clipcap.rs`) and by inspecting the process with standard
tools: it opens no handles that would be unusual for a screen recorder, and
the only cross-process communication is named pipes to its own bundled
FFmpeg child process.

For transparency: during development I deliberately did **not** test the
recorder on VALORANT or any other kernel-anti-cheat-protected game, precisely
to avoid triggering anything during development. So everything above is based
on the APIs used, not on trial and error against Vanguard.

My questions:

1. Is this approach (DXGI Desktop Duplication + WASAPI/process loopback +
   `RegisterHotKey`, all from a separate user-mode process, with no
   injection, hooks, drivers, overlays or memory access) compatible with
   Vanguard's policies?
2. Is there anything about this design that would be likely to look
   suspicious to Vanguard heuristics, and would you recommend changing it
   (e.g. an allow-listing process for the signed release binary)?
3. Is there a recommended channel for a developer in my position to get the
   feature reviewed before release?

I am happy to provide a signed build, source access, or a walkthrough of the
capture path. The goal is a recorder players can use during VALORANT matches
without risking their accounts over a false positive.

Thank you for your time.

[Your name]
CutGut — https://github.com/<owner>/cutgut
