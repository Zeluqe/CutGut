//! Optional GPU-only Desktop Duplication capture.
//!
//! Activated only by CUTGUT_CAPTURE_BACKEND=dxgi_hw. The ordinary ddagrab and
//! dxgi readback paths do not initialize any code in this module. Pixels stay
//! in owned GPU textures from Acquire through NV12 conversion and NVENC; only
//! timestamped, encoded NUT packets are written to the existing ffmpeg child.

mod api;
mod capture;
mod ffmpeg;
mod ffmpeg_loader;
mod thread;

pub(super) use capture::DxgiHwCapture;
pub(super) use thread::HardwareThread;
