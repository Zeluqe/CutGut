# Isolated DXGI → NV12 → NVENC proof of concept

This crate is **not** a member of the CutGut workspace and does not import or modify the production recorder. It is a small NVIDIA-only test binary using:

- `IDXGIOutputDuplication::AcquireNextFrame` and `ReleaseFrame`;
- DXGI output copied into owned GPU resources before ReleaseFrame;
- D3D11 Video Processor with BGRA input and fixed-geometry NV12 output;
- FFmpeg 9.1 shared libraries through `ffmpeg-sys-next` generated from the installed headers;
- the same `ID3D11Device` in `AVHWDeviceContext` / `AVHWFramesContext`, with independently owned COM references;
- `AV_PIX_FMT_D3D11` → `h264_nvenc`, `bf=0`, fixed GOP, then `libavformat` NUT muxing;
- QPC-derived PTS/DTS and a second `ffprobe` verification of the finished file.

There is no CPU staging texture, no raw BGRA/NV12 RAM buffer, no rawvideo pipe and no `Map(D3D11_MAP_READ)` call. The dynamic FFmpeg hardware pool uses non-array, GPU-only NV12 textures (`ArraySize=1`, `CPUAccessFlags=0`), as logged by the first frame.

## Dependencies

The expected SDK location is the local BtbN 9.1 LGPL shared SDK. Do not add it globally to `PATH`.

- `FFMPEG_SDK`: runtime and returned verification paths;
- `FFMPEG_DIR`: lets `ffmpeg-sys-next` find headers/import libraries;
- `LIBCLANG_PATH`: only needed to regenerate bindings. This checkout used the user-local `libclang==18.1.1` wheel.

PowerShell, for one build/run session only:

```powershell
$sdk = 'C:\Users\malpi\AppData\Local\CutGut\ffmpeg-sdk\ffmpeg-n9.1-latest-win64-lgpl-shared-9.1'
$env:FFMPEG_SDK = $sdk
$env:FFMPEG_DIR = $sdk
$env:LIBCLANG_PATH = "$env:LOCALAPPDATA\CutGut\libclang-poc\clang\native"
$oldPath = $env:PATH
$env:PATH = "$sdk\bin;$oldPath"

cargo build --manifest-path tools/dxgi-nvenc-poc/Cargo.toml --target-dir tools/dxgi-nvenc-poc/target -j 1
```

The MSVC linker may require a fresh user-local `%TEMP%` in this environment. Restore `$env:PATH = $oldPath` after the PoC run.

## Probe and capture

```powershell
# Only open the hardware device, NV12 frame pool and NVENC context.
& tools/dxgi-nvenc-poc/target/debug/dxgi-nvenc-poc.exe --probe

# Default benchmark: 1920x1080, 60 fps, 60 seconds, no foreground automation.
& tools/dxgi-nvenc-poc/target/debug/dxgi-nvenc-poc.exe `
  --output tools/dxgi-nvenc-poc/out/overwatch-benchmark.nut

# The same scenario with an explicit duration and output path.
& tools/dxgi-nvenc-poc/target/debug/dxgi-nvenc-poc.exe `
  --width 1920 --height 1080 --fps 60 --duration-secs 60 `
  --output tools/dxgi-nvenc-poc/out/overwatch-benchmark.nut

# Short explicit-recovery case that does not change foreground.
& tools/dxgi-nvenc-poc/target/debug/dxgi-nvenc-poc.exe `
  --frames 90 --no-alt-tab --inject-access-lost-at 60 `
  --output tools/dxgi-nvenc-poc/out/smoke.nut
```

Options: `--output`, `--output-idx`, `--width`, `--height`, `--fps`, `--duration-secs`, `--frames`, `--alt-tab-at`, `--inject-access-lost-at`, `--no-alt-tab`, `--no-inject-access-lost`. `--frames` overrides the frame count calculated from `--duration-secs`.

By default there is **no automatic Alt-Tab and no injected recovery**, so Overwatch can be tested manually in Exclusive Fullscreen without the PoC changing focus or injecting an artificial fault. `--alt-tab-at <frame>` remains an explicit opt-in for the earlier automated foreground scenario. The separate synthetic recovery seam is reported as `ACCESS_LOST_INJECTED`; it is never evidence that a real Alt-Tab raised a native error.

The result requires `POC PASS`. A successful duplication recovery is required when recovery was requested or a native `ACCESS_LOST` occurred; a normal capture with no access-loss event is also valid. Any explicitly requested automatic Alt-Tab must be delivered. On ordinary borderless desktops `native_access_lost=0` can coexist with `injected_access_lost=1` when the test seam is explicitly enabled.

## Repeat diagnostics

`summary.json` and the final stdout block contain the following reason objects, each with `frames` and `milliseconds` measured from the QPC interval of the corresponding capture-loop iteration:

- `wait_timeout`: `AcquireNextFrame` returned `DXGI_ERROR_WAIT_TIMEOUT` and the last valid GPU texture was repeated;
- `unchanged_desktop`: Acquire succeeded with `AccumulatedFrames == 0`, so no new pixel update was encoded and the previous valid texture was repeated;
- `access_lost_recovery`: the capture loop was recovering the duplication; this is an interval/event counter and may cover other reasons;
- `last_frame_replay`: an actual repeated GPU texture was submitted during that recovery.

The recovery wait counter is intentionally not added to the replay total. Actual replay outputs are partitioned into wait timeout, unchanged desktop, or recovery replay. The raw acquisition diagnostic is not an FPS benchmark.

## Generated artifacts

`out/` and `target/` are ignored. A capture creates:

- `*.nut`: encoded H.264 with `cutgut_poc_qpc_start`, `cutgut_poc_qpc_frequency`, origin and backend metadata;
- `*.packets.json`: packet sequence with original QPC tick and final PTS/DTS;
- `*.summary.json`: map counter, recovery counters, Alt-Tab flag and verification flags.

The current validation summary is `out/alt-tab.summary.json`. The cited binary size, frame count, CPU/GPU performance and game 1% lows are intentionally **not** benchmark results. No CapFrameX performance claim is made.

## Correctness details worth retaining

- FFmpeg releases the COM interfaces in `AVHWDeviceContext`. Supplying borrowed pointers without adding references causes a double Release. This PoC uses `device.clone().into_raw()` and `context.clone().into_raw()` on the same device.
- `VideoProcessorOutputView` has no `ArraySlice`. The FFmpeg pool is therefore configured with `initial_pool_size=0`, yielding separate non-array textures. NVENC surface concurrency is limited to 8 and a separate last-valid frame is retained for recovery repetition.
- `QPC → timestamp` uses `av_rescale_q_rnd(..., AV_ROUND_NEAR_INF)`, not truncation. A time base of `1/61440` in NUT is normal: for the 30 fps configuration the packet grid is 0, 2048, 4096, … and maps back to the same QPC frame deadlines.
- `AVERROR_EOF` is `FFERRTAG('E', 'O', 'F', ' ')` with a space as its fourth character.
