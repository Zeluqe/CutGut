use std::io;
use std::process::{Child, Command};
use std::sync::{Arc, Mutex};

#[cfg(target_os = "linux")]
use std::os::unix::process::CommandExt;

/// Gives the UI a way to interrupt a decoder blocked on pipe I/O.
#[derive(Clone, Default)]
pub struct Process(Arc<Mutex<State>>);

#[derive(Default)]
struct State {
    cancelled: bool,
    child: Option<Child>,
}

/// Makes the child die with the thread that spawns it, so an audio child can
/// never outlive the application. Every spawn site here reaps its child in the
/// same scope, so the guard only fires where the parent is really gone: a
/// signal-killed or crashed app skips `on_exit`, and without it a preview's
/// `ffplay` keeps playing as an orphan.
#[cfg(target_os = "linux")]
fn parent_death_guard(command: &mut Command) {
    const PR_SET_PDEATHSIG: i32 = 1;
    const SIGKILL: u64 = 9;

    extern "C" {
        fn prctl(option: i32, arg2: u64, arg3: u64, arg4: u64, arg5: u64) -> i32;
    }

    // SAFETY: `pre_exec` runs after fork and before exec, where only
    // async-signal-safe work is allowed; `prctl` with constant arguments is,
    // and a failure is ignored rather than turning into an allocation.
    unsafe {
        command.pre_exec(|| {
            prctl(PR_SET_PDEATHSIG, SIGKILL, 0, 0, 0);
            Ok(())
        });
    }
}

#[cfg(not(target_os = "linux"))]
fn parent_death_guard(_command: &mut Command) {}

impl Process {
    pub fn spawn(&self, command: &mut Command) -> io::Result<()> {
        parent_death_guard(command);
        let child = command.spawn()?;
        let mut state = self.0.lock().unwrap();
        if state.cancelled {
            drop(state);
            let mut child = child;
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::ErrorKind::Interrupted.into());
        }
        state.child = Some(child);
        Ok(())
    }

    pub fn stdout(&self) -> Option<std::process::ChildStdout> {
        self.0.lock().unwrap().child.as_mut()?.stdout.take()
    }

    pub fn cancel(&self) {
        let mut state = self.0.lock().unwrap();
        state.cancelled = true;
        if let Some(child) = state.child.as_mut() {
            let _ = child.kill();
        }
    }

    pub fn finish(&self) {
        // Both terminating and reaping belong to the worker on normal EOF.
        let child = self.0.lock().unwrap().child.take();
        if let Some(mut child) = child {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    #[cfg(all(test, windows))]
    pub fn id(&self) -> Option<u32> {
        self.0.lock().unwrap().child.as_ref().map(Child::id)
    }

    #[cfg(all(test, target_os = "linux"))]
    pub fn id(&self) -> Option<u32> {
        self.0.lock().unwrap().child.as_ref().map(Child::id)
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::Process;
    use std::time::{Duration, Instant};

    /// Dead means the pid is gone, or it is a zombie the finished thread left
    /// behind: either way nothing is playing.
    fn alive(pid: u32) -> bool {
        let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else {
            return false;
        };
        let state = stat
            .rfind(')')
            .map_or("", |end| stat[end + 1..].trim_start());
        !state.starts_with('Z')
    }

    #[test]
    fn child_cannot_outlive_the_spawning_thread() {
        let pid = std::thread::spawn(|| {
            let process = Process::default();
            let mut command = std::process::Command::new("sleep");
            command.arg("30");
            process.spawn(&mut command).unwrap();
            process.id().unwrap()
        })
        .join()
        .unwrap();

        let deadline = Instant::now() + Duration::from_secs(5);
        while alive(pid) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            !alive(pid),
            "child {pid} outlived the thread that spawned it"
        );
    }
}
