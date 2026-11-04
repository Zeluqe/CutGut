# ✂️ CutGut

[![Version](https://img.shields.io/badge/version-202608240--7--0-blue.svg)](https://github.com/Zeluqe/CutGut/releases/tag/202608240-7-0)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)
[![Python](https://img.shields.io/badge/Python-3.10%2B-brightgreen.svg)](https://www.python.org/)
[![FFmpeg](https://img.shields.io/badge/FFmpeg-Supported-red.svg)](https://ffmpeg.org/)
[![Platform](https://img.shields.io/badge/Platform-Windows-lightgrey.svg)]()

[![Download CutGut.exe](https://img.shields.io/badge/Download-CutGut.exe%20(Build%20202608240--7--0)-2563eb?logo=windows&style=for-the-badge)](https://github.com/Zeluqe/CutGut/releases/download/202608240-7-0/CutGut.exe)

> **Modern Windows 11 Fluent UI video trimming, interactive social framing/cropping, next-gen AV1/HEVC/H.264 compression with guaranteed hard file-size limits tailored for Discord (20 MB free tier, 50 MB / 500 MB Nitro), YouTube Shorts, TikTok, Reels, and social platforms.**

CutGut provides frame-accurate video clipping, Windows 11 Fluent UI aesthetic, rich interactive timeline with IN/OUT markers and range highlighting, hardware-accelerated video canvas with dimmed 9:16/1:1 crop overlays, 1-click lossless PNG frame capture, social export presets, real-time quality grading (bppf), dedicated side-by-side A/B video player comparison, 1-click in-app auto-updates, custom output directory management, safe source recycling policies, hardware-accelerated **AV1 NVENC**, **HEVC NVENC**, **H.264 NVENC** & **AMD AMF** GPU encoding, task queue batch processing, and atomic hard-limit verification.

---

## 🌟 Key Features

- 💎 **Next-Gen Codec Suite & Smart Hardware Acceleration**:
  - **AV1 (`av1_nvenc` & `libsvtav1`)**: Superior visual fidelity and detail retention at tiny file sizes on NVIDIA RTX 40+ GPUs or CPU.
  - **HEVC / H.265 (`hevc_nvenc` & `libx265`)**: High-efficiency compression (~35% cleaner picture at identical bitrates).
  - **H.264 / AVC (`h264_nvenc` & `libx264`)**: Maximum universal compatibility with all web browsers, legacy phones, and Discord.
  - **Hardware Probing via Real Encode Tests**: FFmpeg capabilities are verified with a 1-frame test encoding (not just string listing) and cached in memory.
  - **Explicit Fallback & Automatic Plan Recalculation**: If hardware encoding is unsupported by the GPU, CutGut falls back cleanly to CPU with a clear explanation and recalibrates the bitrate plan.
- 🛡️ **Strict Hard Limit Guarantee (1 MB = 1,000,000 Bytes)**:
  - Output file size is mathematically guaranteed to stay $\le \text{target\_mb} \times 1\,000\,000$ bytes.
  - Initial encode targets 98.0% of the limit to provide a safe 2% cushion for MP4 container metadata and `moov` atom muxing.
  - Audio and container overhead are deducted upfront; no audio budget is wasted when the input video has no audio track.
  - Encodes to a unique temporary file (`temp/`) and performs atomic validation.
- 🔄 **3-Attempt Source-Based Retry Loop**:
  - If a file ever exceeds the hard limit due to extreme scene complexity, CutGut automatically re-encodes **from the original source** using the **exact user-selected codec and preset** (using strict hardware CBR or 2-pass constraints).
  - **Never drops back to libx264 veryfast**; your chosen codec and quality parameters are strictly respected across all attempts.
- 🎨 **Windows 11 / Fluent UI (Wave 7)**:
  - Dark graphite card architecture (`#141416` / `#1c1c1f`) with subtle 1px borders and rounded corners.
  - Separated controls: **Size Limit**, **Video Codec**, and **Encoder Engine / Speed** in a clean 3-column row.
  - Real-time compatibility notice explaining playback requirements (e.g. AV1/HEVC receiver support).
- ⏱️ **Rich Interactive Fluent Timeline (`FluentTimelineWidget`)**:
  - Distinct time track with translucent Fluent blue selection range.
  - Visual green (IN) and red (OUT) markers with drag & drop adjustments.
  - Floating timestamp tooltip (`MM:SS.ms`) on hover and scrubbing.
  - Subtle floating toast notifications for instant user feedback.
- 📱 **Interactive Framing & Crop Presets (`CropOverlay` / `CropBox`)**:
  - **Vertical 9:16**: Instant conversion of gameplay/widescreen videos into YouTube Shorts, TikTok, and Instagram Reels with dark dimmed vignette outside the active frame.
  - **Square 1:1**: Crop to square for Discord, social posts, and memes.
  - **Horizontal 16:9 & Original**: Full widescreen preservation.
  - **Interactive Drag & Align**: Move the framing box directly with your mouse over the live video, or use 1-click alignment buttons (`[ ◀ Lewo ]`, `[ 🎯 Środek ]`, `[ Prawo ▶ ]`).
- 📸 **Lossless PNG Frame Capture (`extract_frame_png`)**:
  - Click `[ 📸 Klatka PNG ]` to instantly extract and save the current video frame as a full-resolution PNG to the output directory (respecting any active crop).
- 🔬 **Shared-Parameter Quality Preview Sample (`create_quality_preview`)**:
  - Test the actual encoded video quality on dynamic scenes before running the full export with `[ 🔬 Sprawdź jakość w tym momencie ]`.
  - Encodes a rapid 6-second sample using the **identical video arguments, codec, preset, and filters** as the full export.
- 👥 **Dedicated Side-by-Side A/B Quality Comparison Window (`QualityComparisonDialog`)**:
  - Non-blocking separate comparison window displaying the trimmed original vs. the compressed output / quality sample.
  - Single synchronized timeline and play/pause controls with automated drift correction.
- ⚡ **Instant Lossless Remuxing (`can_stream_copy`)**:
  - If a clip or file already fits under the target limit without cropping and matches the requested codec, CutGut automatically copies streams directly (`-c copy`) in ~0.2 seconds without re-compression!
- ⚙️ **Safe Source File Management (`SourceCleanupPolicy`)**:
  - Configurable source cleanup preferences in Settings: **Keep original** (default), **Ask every time**, **Recycle Bin (auto)** via Windows Shell API, or **Permanent Delete**.
- 📋 **Batch Processing & Job Queue (`EncodeJob`)**:
  - Interactive queue panel with per-task progress, status tracking, and cancel/delete controls.
- 🌐 **Multi-Language (Polski 🇵🇱 / English 🇬🇧)**:
  - Instant on-the-fly UI language switching persisted across sessions.
- 📖 **Comprehensive Export Documentation**:
  - Detailed design guide in [docs/EXPORT_QUALITY_AND_HARD_LIMIT.md](docs/EXPORT_QUALITY_AND_HARD_LIMIT.md).

---

## 🚀 Quick Start & Installation

### Prerequisites
- **Python 3.10+**
- **[FFmpeg](https://ffmpeg.org/)** (installed and added to PATH, or placed in the application folder).

### 1. Clone the repository
```bash
git clone https://github.com/Zeluqe/CutGut.git
cd CutGut
```

### 2. Set up virtual environment & install dependencies
```bash
python -m venv venv
venv\Scripts\activate   # On Windows
pip install -r requirements.txt
```

### 3. Run Desktop GUI
```bash
python gui.py
```
*(Or double-click `Uruchom_CutGut.bat`)*

---

## 💻 CLI Usage

CutGut includes a standalone CLI tool for automated batch processing:

```bash
# Basic trim to Discord 20MB limit using AV1 GPU encoder
python cli.py input.mp4 --start 10.0 --end 35.0 --target 20mb --codec av1

# Export using HEVC GPU HQ
python cli.py gameplay.mp4 -s 0 -e 60 --target 20mb --codec hevc --speed hq

# Explain bitrate plan, container overhead, and bit density before encoding
python cli.py gameplay.mp4 --target 20mb --codec av1 --explain-plan

# Generate a 6-second preview sample with identical AV1 parameters
python cli.py gameplay.mp4 --target 20mb --codec av1 --preview-at 15.0
```

### CLI Options:
- `-s, --start`: Start timestamp in seconds (default: `0.0`).
- `-e, --end`: End timestamp in seconds (default: full length).
- `-t, --target`: Target hard limit (`20mb`, `10mb`, `50mb`, `500mb`, or number in MB).
- `--codec`: `h264` (compatibility), `hevc` (high efficiency), `av1` (next-gen efficiency).
- `--speed`: `hq` (high quality, default), `fast`, `balanced`.
- `--encoder`: Backward-compatibility flag (`nvenc`, `amf`, `cpu`, `hevc`, `av1_nvenc`, `av1_cpu`).
- `--explain-plan`: Print detailed bitrate allocation and bppf density calculation.
- `--preview-at`: Generate 6-second test sample without full export.
- `--crop`: Framing mode (`9:16`, `1:1`, `16:9`, `original`, or `w:h:x:y`).
- `-o, --output`: Destination file path.
- `--output-dir`: Output folder.

---

## 🧪 Running Unit & Integration Tests

To run the comprehensive test suite verifying budget mathematics, audio handling, codec resolution, retry logic, and preview parity:

```bash
python -m unittest test_encoder.py
```

---

## 📄 License
This project is licensed under the MIT License. See the [LICENSE](LICENSE) file for details.
