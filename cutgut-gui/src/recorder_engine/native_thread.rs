use std::process::ChildStdin;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use super::dxgi_capture::{CaptureThread, DxgiCapture};
use super::dxgi_hw::{DxgiHwCapture, HardwareThread};
use std::sync::Arc;

/// Construction-time native backend choice. Both modes keep the old
/// monitor-control contract; only their frame transport differs.
pub(super) struct OutputSwitch {
    pub(super) target_output: Arc<AtomicU32>,
    pub(super) pending_output_switch: Arc<AtomicBool>,
}

pub(super) enum NativeCapture {
    Readback(DxgiCapture),
    Hardware(DxgiHwCapture),
}

pub(super) struct NativeCaptureThread {
    variant: NativeCaptureThreadVariant,
}

enum NativeCaptureThreadVariant {
    Readback(CaptureThread),
    Hardware(HardwareThread),
}

pub(super) fn claim_pending_output_switch(
    pending: &AtomicBool,
    target_output: &AtomicU32,
    current_output: u32,
) -> bool {
    let claimed = pending.swap(false, Ordering::SeqCst);
    if claimed {
        target_output.store(current_output, Ordering::SeqCst);
    }
    claimed
}

fn dxgi_hw_interrupted(reason: &str) -> String {
    format!("Recording session interrupted by dxgi_hw backend failure: {reason}")
}

impl NativeCaptureThread {
    pub(super) fn start(
        capture: NativeCapture,
        stdin: ChildStdin,
        fps: u32,
    ) -> Result<Self, String> {
        let variant = match capture {
            NativeCapture::Readback(capture) => {
                NativeCaptureThreadVariant::Readback(CaptureThread::start(capture, stdin, fps)?)
            }
            NativeCapture::Hardware(capture) => {
                NativeCaptureThreadVariant::Hardware(HardwareThread::start(capture, stdin, fps)?)
            }
        };
        Ok(Self { variant })
    }

    pub(super) fn request_output_switch(&self, output_idx: u32) {
        match &self.variant {
            NativeCaptureThreadVariant::Readback(thread) => {
                thread.request_output_switch(output_idx)
            }
            NativeCaptureThreadVariant::Hardware(thread) => {
                thread.request_output_switch(output_idx)
            }
        }
    }

    pub(super) fn cancel_pending_output_switch(&self, current_output: u32) -> bool {
        match &self.variant {
            NativeCaptureThreadVariant::Readback(thread) => {
                thread.cancel_pending_output_switch(current_output)
            }
            NativeCaptureThreadVariant::Hardware(thread) => {
                thread.cancel_pending_output_switch(current_output)
            }
        }
    }

    pub(super) fn active_output_idx(&self) -> u32 {
        match &self.variant {
            NativeCaptureThreadVariant::Readback(thread) => thread.active_output_idx(),
            NativeCaptureThreadVariant::Hardware(thread) => thread.active_output_idx(),
        }
    }

    pub(super) fn signal_stop(&self) {
        match &self.variant {
            NativeCaptureThreadVariant::Readback(thread) => thread.signal_stop(),
            NativeCaptureThreadVariant::Hardware(thread) => thread.signal_stop(),
        }
    }

    pub(super) fn join(&mut self) {
        match &mut self.variant {
            NativeCaptureThreadVariant::Readback(thread) => thread.join(),
            NativeCaptureThreadVariant::Hardware(thread) => {
                thread.join();
                if let Some(reason) = thread.take_failure() {
                    super::warn(dxgi_hw_interrupted(&reason));
                }
            }
        }
    }
}

impl Drop for NativeCaptureThread {
    fn drop(&mut self) {
        self.join();
    }
}

#[cfg(test)]
mod tests {
    use super::{claim_pending_output_switch, dxgi_hw_interrupted};

    #[test]
    fn backend_failure_reaches_users_as_an_interruption() {
        let message = dxgi_hw_interrupted("encode failed: Broken pipe");
        assert!(message.contains("Recording session interrupted"));
        assert!(message.contains("dxgi_hw backend failure"));
        assert!(message.contains("Broken pipe"));
    }

    #[test]
    fn pending_output_switch_is_cancelled_only_once() {
        use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

        let pending = AtomicBool::new(true);
        let target = AtomicU32::new(u32::MAX);
        assert!(claim_pending_output_switch(&pending, &target, 2));
        assert_eq!(target.load(Ordering::SeqCst), 2);
        assert!(!claim_pending_output_switch(&pending, &target, 3));
        assert_eq!(target.load(Ordering::SeqCst), 2);
        assert!(!pending.load(Ordering::SeqCst));
    }
}
