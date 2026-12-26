use std::process::ChildStdin;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use super::super::dxgi_capture::{
    frame_deadline, ms_to_ticks, qpc_frequency, qpc_now, take_switch_request, wait_until,
    PendingSwitch, SwitchFailureAction, SwitchRequest, RECOVERY_BACKOFF_MS,
};
use super::super::{engine_log, unix_micros_now};
use super::capture::{DxgiHwCapture, PollOutcome, MAP_READ_CALLS};
use super::ffmpeg::{Encoder, Frame, Muxer};

#[derive(Default)]
struct AccessLostRecovery {
    attempts: u32,
    logged_access_lost: bool,
    last_error: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
struct RecoverySummary {
    attempts: u32,
    last_error: Option<String>,
}

impl AccessLostRecovery {
    fn retry_delay(&self) -> u64 {
        let index = (self.attempts.saturating_sub(1) as usize).min(RECOVERY_BACKOFF_MS.len() - 1);
        RECOVERY_BACKOFF_MS[index]
    }

    fn on_access_lost(&mut self) -> (bool, u64) {
        self.attempts = self.attempts.saturating_add(1);
        let first = !self.logged_access_lost;
        self.logged_access_lost = true;
        (first, self.retry_delay())
    }

    fn on_recovery_error(&mut self, error: String) -> u64 {
        self.attempts = self.attempts.saturating_add(1);
        self.last_error = Some(error);
        self.retry_delay()
    }

    fn on_new_frame(&mut self) -> Option<RecoverySummary> {
        if self.attempts == 0 {
            return None;
        }
        self.logged_access_lost = false;
        Some(RecoverySummary {
            attempts: std::mem::take(&mut self.attempts),
            last_error: self.last_error.take(),
        })
    }
}

pub(in super::super) struct HardwareThread {
    stop: Arc<AtomicBool>,
    target_output: Arc<AtomicU32>,
    active_output: Arc<AtomicU32>,
    failure: BackendFailure,
    pending_output_switch: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

type BackendFailure = Arc<Mutex<Option<String>>>;

fn report_failure(failure: &BackendFailure, reason: String) {
    engine_log(&format!("DXGI_HW: backend failure: {reason}"));
    let mut stored = failure
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if stored.is_none() {
        *stored = Some(reason);
    }
}

impl HardwareThread {
    pub(in super::super) fn start(
        capture: DxgiHwCapture,
        stdin: ChildStdin,
        fps: u32,
    ) -> Result<Self, String> {
        let stop = Arc::new(AtomicBool::new(false));
        let target_output = Arc::new(AtomicU32::new(u32::MAX));
        let pending_output_switch = Arc::new(AtomicBool::new(false));
        let active_output = Arc::new(AtomicU32::new(capture.output_idx));
        let failure = Arc::new(Mutex::new(None));
        let handle = std::thread::Builder::new()
            .name("cutgut-dxgi-hw".into())
            .spawn({
                let stop = Arc::clone(&stop);
                let target_output = Arc::clone(&target_output);
                let pending_output_switch = Arc::clone(&pending_output_switch);
                let active_output = Arc::clone(&active_output);
                let failure = Arc::clone(&failure);
                move || {
                    let _com = super::super::ComApartment::init("dxgi_hw capture");
                    capture.stream(
                        stdin,
                        fps,
                        stop,
                        super::super::native_thread::OutputSwitch {
                            target_output,
                            pending_output_switch,
                        },
                        active_output,
                        failure,
                    );
                }
            })
            .map_err(|error| format!("could not spawn dxgi_hw capture thread: {error}"))?;
        Ok(Self {
            stop,
            target_output,
            active_output,
            pending_output_switch,
            failure,
            handle: Some(handle),
        })
    }

    pub(in super::super) fn request_output_switch(&self, output_idx: u32) {
        self.target_output.store(output_idx, Ordering::SeqCst);
    }

    pub(in super::super) fn cancel_pending_output_switch(&self, current_output: u32) -> bool {
        super::super::native_thread::claim_pending_output_switch(
            &self.pending_output_switch,
            &self.target_output,
            current_output,
        )
    }

    pub(in super::super) fn active_output_idx(&self) -> u32 {
        self.active_output.load(Ordering::SeqCst)
    }

    pub(in super::super) fn signal_stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
    }

    pub(in super::super) fn join(&mut self) {
        self.signal_stop();
        if let Some(handle) = self.handle.take() {
            if handle.join().is_err() {
                report_failure(&self.failure, "capture thread panicked".into());
            }
        }
    }

    pub(in super::super) fn take_failure(&self) -> Option<String> {
        self.failure
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
    }
}

impl Drop for HardwareThread {
    fn drop(&mut self) {
        self.join();
    }
}

impl DxgiHwCapture {
    fn stream(
        mut self,
        stdin: ChildStdin,
        fps: u32,
        stop: Arc<AtomicBool>,
        output_switch: super::super::native_thread::OutputSwitch,
        active_output: Arc<AtomicU32>,
        failure: BackendFailure,
    ) {
        let super::super::native_thread::OutputSwitch {
            target_output,
            pending_output_switch,
        } = output_switch;
        let _timer = crate::player::TimerResolution::raise();
        let frequency = qpc_frequency();
        let start = qpc_now();
        let mut encoder = match Encoder::new(
            &self.device,
            &self.context,
            super::ffmpeg::EncoderSettings {
                codec_name: self.codec_name.clone(),
                width: self.width(),
                height: self.height(),
                fps: fps.max(1),
                bitrate_mbps: self.bitrate_mbps,
                qpc_start: start,
                qpc_frequency: frequency,
            },
        ) {
            Ok(encoder) => encoder,
            Err(error) => {
                report_failure(&failure, format!("encoder initialization failed: {error}"));
                return;
            }
        };
        let mut muxer = match Muxer::new(&encoder, Box::new(stdin), start, frequency) {
            Ok(muxer) => muxer,
            Err(error) => {
                report_failure(
                    &failure,
                    format!("NUT muxer initialization failed: {error}"),
                );
                return;
            }
        };

        let target_fps = u64::from(fps.max(1));
        let mut frame_index = 0u64;
        let mut recovery = AccessLostRecovery::default();
        let mut next_retry_qpc = 0i64;
        let mut in_recovery = false;
        let mut pending_switch: Option<PendingSwitch> = None;
        let mut switch_next_retry_qpc = 0i64;
        let mut last_valid: Option<Frame> = None;
        let mut encoded_frames = 0u64;
        let mut repeated_frames = 0u64;

        while !stop.load(Ordering::SeqCst) {
            let deadline = frame_deadline(start, frame_index, frequency, target_fps);
            if !wait_until(deadline, frequency, &stop) {
                break;
            }
            let now = qpc_now();
            if let Some(request) = take_switch_request(
                &target_output,
                self.output_idx,
                pending_switch.map(|pending| pending.target_output),
                &mut self.last_failed,
                15_000_000,
            ) {
                match request {
                    SwitchRequest::Start(target) => {
                        engine_log(&format!(
                            "DXGI_HW: switching output {} -> {target}",
                            self.output_idx
                        ));
                        self.duplication = None;
                        pending_switch = Some(PendingSwitch::new(self.output_idx, target));
                        pending_output_switch.store(true, Ordering::SeqCst);
                        switch_next_retry_qpc = now;
                        in_recovery = false;
                    }
                    SwitchRequest::Cancel => {
                        engine_log(&format!(
                            "DXGI_HW: output switch cancelled; staying on output {}",
                            self.output_idx
                        ));
                        pending_switch = None;
                        pending_output_switch.store(false, Ordering::SeqCst);
                        in_recovery = true;

                        next_retry_qpc = now;
                    }
                }
            }

            if let Some(mut pending) = pending_switch {
                if now >= switch_next_retry_qpc {
                    match self.try_switch_output(pending.target_output) {
                        Ok(()) => {
                            engine_log("DXGI_HW: output switch recovered");
                            active_output.store(self.output_idx, Ordering::SeqCst);
                            pending_switch = None;
                            pending_output_switch.store(false, Ordering::SeqCst);
                            in_recovery = false;

                            self.last_failed = None;
                        }
                        Err(error) => match pending.on_failure() {
                            SwitchFailureAction::Retry { delay_ms } => {
                                switch_next_retry_qpc = now + ms_to_ticks(delay_ms, frequency);
                                pending_switch = Some(pending);
                            }
                            SwitchFailureAction::Rollback { previous_output } => {
                                engine_log(&format!(
                                    "DXGI_HW: switch failed ({error}); rolling back to output {previous_output}"
                                ));
                                match self.try_switch_output(previous_output) {
                                    Ok(()) => {
                                        active_output.store(previous_output, Ordering::SeqCst);
                                        pending_switch = None;
                                        pending_output_switch.store(false, Ordering::SeqCst);
                                        in_recovery = false;

                                        self.last_failed =
                                            Some((pending.target_output, unix_micros_now()));
                                    }
                                    Err(rollback_error) => {
                                        engine_log(&format!(
                                            "DXGI_HW: rollback failed: {rollback_error}"
                                        ));
                                        pending_switch = None;
                                        pending_output_switch.store(false, Ordering::SeqCst);
                                        in_recovery = true;

                                        next_retry_qpc =
                                            now + ms_to_ticks(RECOVERY_BACKOFF_MS[0], frequency);
                                    }
                                }
                            }
                        },
                    }
                }
            }

            if pending_switch.is_none() && !self.has_duplication() {
                if !in_recovery {
                    in_recovery = true;

                    next_retry_qpc = now + ms_to_ticks(recovery.retry_delay(), frequency);
                } else if now >= next_retry_qpc {
                    match self.try_recover() {
                        Ok(()) => {
                            active_output.store(self.output_idx, Ordering::SeqCst);
                            in_recovery = false;
                        }
                        Err(error) => {
                            next_retry_qpc =
                                now + ms_to_ticks(recovery.on_recovery_error(error), frequency);
                        }
                    }
                }
            }

            if pending_switch.is_none() && self.has_duplication() {
                match self.poll(&encoder) {
                    PollOutcome::NewFrame(frame) => {
                        if let Some(summary) = recovery.on_new_frame() {
                            let error = summary
                                .last_error
                                .map(|error| format!("; last recovery error: {error}"))
                                .unwrap_or_default();
                            engine_log(&format!(
                                "DXGI_HW: recovered after {} capture/recovery attempts; D3D11 device and QPC preserved{error}",
                                summary.attempts
                            ));
                        }
                        last_valid = frame.clone_ref().ok();
                        if let Err(error) = encoder.encode(&mut muxer, frame, deadline) {
                            report_failure(&failure, format!("encode failed: {error}"));
                            break;
                        }
                        encoded_frames += 1;
                    }
                    PollOutcome::NoFrame => {
                        if let Some(last) = last_valid.as_ref() {
                            match last.clone_ref().map_err(|error| error.to_string()) {
                                Ok(frame) => {
                                    if let Err(error) = encoder.encode(&mut muxer, frame, deadline)
                                    {
                                        report_failure(
                                            &failure,
                                            format!("replay encode failed: {error}"),
                                        );
                                        break;
                                    }
                                    encoded_frames += 1;
                                    repeated_frames += 1;
                                }
                                Err(error) => {
                                    engine_log(&format!("DXGI_HW: replay clone failed: {error}"))
                                }
                            }
                        }
                    }
                    PollOutcome::AccessLost => {
                        let (first, delay) = recovery.on_access_lost();
                        if first {
                            engine_log("DXGI_HW: ACCESS_LOST; recreating only the duplication");
                        }
                        self.duplication = None;
                        in_recovery = true;
                        next_retry_qpc = now + ms_to_ticks(delay, frequency);
                        if let Some(last) = last_valid.as_ref() {
                            if let Ok(frame) = last.clone_ref() {
                                if let Err(error) = encoder.encode(&mut muxer, frame, deadline) {
                                    report_failure(
                                        &failure,
                                        format!("recovery replay failed: {error}"),
                                    );
                                    break;
                                }
                                encoded_frames += 1;
                                repeated_frames += 1;
                            }
                        }
                    }
                    PollOutcome::Error(error) => {
                        report_failure(&failure, format!("capture error: {error}"));
                        break;
                    }
                }
            } else if let Some(last) = last_valid.as_ref() {
                if let Ok(frame) = last.clone_ref() {
                    if let Err(error) = encoder.encode(&mut muxer, frame, deadline) {
                        report_failure(&failure, format!("recovery replay failed: {error}"));
                        break;
                    }
                    encoded_frames += 1;
                    repeated_frames += 1;
                }
            }
            frame_index = frame_index.saturating_add(1);
        }

        match encoder.finish(&mut muxer) {
            Ok(()) => {
                let (pts, dts) = muxer.last_timestamps();
                let tb = muxer.time_base();
                engine_log(&format!(
                    "DXGI_HW: stages send_frame={encoded_frames} receive_packet={} nut_packets={} time_base={}/{}",
                    encoder.encoder_packet_count(),
                    muxer.packet_count(),
                    tb.num,
                    tb.den,
                ));
                engine_log(&format!(
                    "DXGI_HW: capture stopped; map_read_calls={MAP_READ_CALLS} packets={} monotonic_pts_dts=true last_pts={pts:?} last_dts={dts:?} new_frames={} repeated_frames={repeated_frames}",
                    muxer.packet_count(),
                    encoded_frames - repeated_frames,
                ));
            }
            Err(error) => report_failure(&failure, format!("encoder shutdown failed: {error}")),
        }
        drop(muxer);
        engine_log("DXGI_HW: capture thread stopped");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn access_lost_backoff_caps_and_resets_after_fresh_frame() {
        let mut recovery = AccessLostRecovery::default();
        assert_eq!(recovery.on_access_lost(), (true, 50));
        // Recreation may repeatedly return ACCESS_LOST before a real frame.
        assert_eq!(recovery.on_access_lost(), (false, 100));
        assert_eq!(recovery.on_recovery_error("still lost".into()), 200);
        assert_eq!(recovery.on_access_lost(), (false, 500));
        assert_eq!(recovery.on_recovery_error("last error".into()), 500);

        let summary = recovery.on_new_frame().expect("recovery summary");
        assert_eq!(summary.attempts, 5);
        assert_eq!(summary.last_error.as_deref(), Some("last error"));
        assert!(recovery.on_new_frame().is_none());
        assert_eq!(recovery.on_access_lost(), (true, 50));
    }
}
