use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepeatCause {
    WaitTimeout,
    UnchangedDesktop,
    RecoveryReplay,
}

#[derive(Debug, Default)]
struct Counter {
    frames: u64,
    qpc_ticks: u128,
}

#[derive(Clone, Debug, Serialize)]
pub struct CounterSummary {
    pub frames: u64,
    pub milliseconds: f64,
}

#[derive(Clone, Debug, Serialize)]
pub struct RepeatSummary {
    pub wait_timeout: CounterSummary,
    pub access_lost_recovery: CounterSummary,
    pub last_frame_replay: CounterSummary,
    pub unchanged_desktop: CounterSummary,
}

impl Counter {
    fn record(&mut self, elapsed_qpc: i64) {
        self.frames += 1;
        self.qpc_ticks += elapsed_qpc.max(0) as u128;
    }

    fn summary(&self, qpc_frequency: i64) -> CounterSummary {
        let milliseconds = self.qpc_ticks as f64 * 1000.0 / qpc_frequency.max(1) as f64;
        CounterSummary {
            frames: self.frames,
            milliseconds,
        }
    }
}

/// One QPC interval per capture-loop iteration. Recovery intervals and the
/// number of replayed textures are intentionally separate counters.
pub struct RepeatDiagnostics {
    previous_qpc: i64,
    wait_timeout: Counter,
    recovery: Counter,
    recovery_replay: Counter,
    unchanged_desktop: Counter,
}

impl RepeatDiagnostics {
    pub fn new(qpc_start: i64) -> Self {
        Self {
            previous_qpc: qpc_start,
            wait_timeout: Counter::default(),
            recovery: Counter::default(),
            recovery_replay: Counter::default(),
            unchanged_desktop: Counter::default(),
        }
    }

    pub fn finish_iteration(
        &mut self,
        now_qpc: i64,
        was_recovering: bool,
        cause: Option<RepeatCause>,
    ) {
        let elapsed = now_qpc - self.previous_qpc;
        self.previous_qpc = now_qpc;
        if was_recovering {
            self.recovery.record(elapsed);
        }
        match cause {
            Some(RepeatCause::WaitTimeout) => self.wait_timeout.record(elapsed),
            Some(RepeatCause::UnchangedDesktop) => self.unchanged_desktop.record(elapsed),
            Some(RepeatCause::RecoveryReplay) => self.recovery_replay.record(elapsed),
            None => {}
        }
    }

    pub fn finish(self, qpc_frequency: i64) -> RepeatSummary {
        RepeatSummary {
            wait_timeout: self.wait_timeout.summary(qpc_frequency),
            access_lost_recovery: self.recovery.summary(qpc_frequency),
            last_frame_replay: self.recovery_replay.summary(qpc_frequency),
            unchanged_desktop: self.unchanged_desktop.summary(qpc_frequency),
        }
    }
}

impl RepeatSummary {
    pub fn print(&self) {
        for (name, value) in [
            ("wait_timeout", &self.wait_timeout),
            ("access_lost_recovery", &self.access_lost_recovery),
            ("last_frame_replay", &self.last_frame_replay),
            ("unchanged_desktop", &self.unchanged_desktop),
        ] {
            println!(
                "REPEAT_REASON name={name} frames={} duration_ms={:.3}",
                value.frames, value.milliseconds
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_intervals_by_reason_without_hiding_recovery_replays() {
        let mut stats = RepeatDiagnostics::new(1_000);
        stats.finish_iteration(1_050, false, Some(RepeatCause::WaitTimeout));
        stats.finish_iteration(1_100, true, Some(RepeatCause::RecoveryReplay));
        stats.finish_iteration(1_150, false, Some(RepeatCause::UnchangedDesktop));
        stats.finish_iteration(1_175, false, None);
        let result = stats.finish(1_000);
        assert_eq!(result.wait_timeout.frames, 1);
        assert_eq!(result.wait_timeout.milliseconds, 50.0);
        assert_eq!(result.access_lost_recovery.frames, 1);
        assert_eq!(result.access_lost_recovery.milliseconds, 50.0);
        assert_eq!(result.last_frame_replay.frames, 1);
        assert_eq!(result.last_frame_replay.milliseconds, 50.0);
        assert_eq!(result.unchanged_desktop.frames, 1);
        assert_eq!(result.unchanged_desktop.milliseconds, 50.0);
    }
}
