//! Clip assembly for the recorder: picking sealed bundles out of the
//! in-RAM replay buffer, cutting each audio track per bundle against
//! its sealed wall-clock span (`segment_windows`), and writing the
//! `.cutgut.json` manifest. The final mux runs as a below-normal-
//! priority FFmpeg fed straight from RAM through named pipes (one
//! continuous stream for H.264 and for single-session AV1/HEVC), so
//! a multi-minute clip writes no segment files and the game keeps
//! the CPU and the disk. Only a multi-session AV1/HEVC splice still
//! materialises one chunk file per session (+ playlist) in a scratch
//! dir, deleted right after the mux — the HLS demuxer resolves
//! playlist URIs against the playlist directory and never reaches a
//! pipe path.

use std::io::{BufWriter, Read};

use super::*;

/// Picks the bundles for a clip of `seconds` seconds: drops the
/// final bundle of sessions that ended in error (their tail may be
/// truncated on the pipe) while cleanly ended sessions keep theirs,
/// keeps the newest `seconds` worth of indices, and — for AV1 —
/// drops bundles whose session header never arrived (the session
/// died mid-init, so they cannot be rebuilt into standalone
/// segments).
fn pick_bundles(
    bundles: Vec<VideoBundle>,
    session_starts: &[u64],
    failed_starts: &[u64],
    seconds: u32,
    av1: bool,
) -> Vec<VideoBundle> {
    let available: Vec<u64> = bundles.iter().map(|bundle| bundle.index).collect();
    let available =
        clipcap::drop_failed_session_final_indices(&available, session_starts, failed_starts);
    let picked_set = clipcap::select_clip_indices(&available, seconds);
    let mut picked: Vec<VideoBundle> = bundles
        .into_iter()
        .filter(|bundle| picked_set.contains(&bundle.index))
        .collect();
    if av1 {
        picked.retain(|bundle| bundle.header.is_some());
    }
    picked
}

/// One continuous AV1/HEVC run inside a clip: every bundle of one
/// capture session, fed to the mux as a single fMP4 stream (session
/// header once, then the fragments back-to-back) instead of one
/// segment file/pipe per half-second bundle.
struct Av1Chunk {
    session_start: u64,
    first_index: u64,
    duration_secs: f64,
    header: Arc<Vec<u8>>,
    start_us: i64,
    end_us: i64,
    bundles: Vec<VideoBundle>,
}

fn group_av1_chunks(picked: &[VideoBundle]) -> Result<Vec<Av1Chunk>, String> {
    let mut chunks: Vec<Av1Chunk> = Vec::new();
    for bundle in picked {
        let header = bundle
            .header
            .clone()
            .ok_or_else(|| "missing session header".to_string())?;
        match chunks.last_mut() {
            Some(chunk) if chunk.session_start == bundle.session_start => {
                chunk.bundles.push(bundle.clone());
                chunk.end_us = bundle.end_us;
            }
            _ => chunks.push(Av1Chunk {
                session_start: bundle.session_start,
                first_index: bundle.index,
                duration_secs: 0.0,
                header,
                start_us: bundle.start_us,
                end_us: bundle.end_us,
                bundles: vec![bundle.clone()],
            }),
        }
    }
    for chunk in &mut chunks {
        chunk.duration_secs = (chunk.end_us - chunk.start_us).max(1) as f64 / 1_000_000.0;
    }
    Ok(chunks)
}

// ---------------------------------------------------------------------------
// Named-pipe feeders: the mux FFmpeg reads its inputs from RAM.
//
// Each input gets one pipe server (overlapped handle so connect/write
// waits can poll the cancellation token and never hang the assembly
// thread when the child dies early). A writer thread owns the server
// end after spawn — dropping it (finish, error or panic) closes the
// handle, which is exactly the EOF/error the reader needs.

const PIPE_ACCESS_OUTBOUND: u32 = 0x0000_0002;
const FILE_FLAG_OVERLAPPED: u32 = 0x4000_0000;
const PIPE_REJECT_REMOTE_CLIENTS: u32 = 0x0000_0008;
const ERROR_PIPE_CONNECTED: u32 = 535;
const ERROR_IO_PENDING: u32 = 997;
const ASSEMBLE_PIPE_BUFFER_BYTES: u32 = 1024 * 1024;

#[repr(C)]
struct PipeOverlapped {
    internal: usize,
    internal_high: usize,
    offset: u32,
    offset_high: u32,
    event: *mut c_void,
}

struct PipeServer {
    path: String,
    handle: *mut c_void,
    event: *mut c_void,
    cancelled: Arc<AtomicBool>,
}

// SAFETY: the kernel handles are thread-safe; the overlapped state
// itself is only touched by the single writer thread that owns the
// connected end (the main thread only flips the atomic token).
unsafe impl Send for PipeServer {}
unsafe impl Sync for PipeServer {}

impl PipeServer {
    fn create(kind: &str, unique: u128) -> Result<Arc<Self>, String> {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let seq = SEQ.fetch_add(1, Ordering::SeqCst);
        let path = format!(
            "\\\\.\\pipe\\CutGutAssemble-{}-{unique}-{seq}-{kind}",
            std::process::id()
        );
        let name = wide(&path);
        // SAFETY: name is a NUL-terminated wide path; the returned
        // handle is checked against the invalid sentinel before use
        // and closed exactly once in Drop.
        let handle = unsafe {
            CreateNamedPipeW(
                name.as_ptr(),
                PIPE_ACCESS_OUTBOUND | FILE_FLAG_OVERLAPPED,
                PIPE_REJECT_REMOTE_CLIENTS,
                1,
                ASSEMBLE_PIPE_BUFFER_BYTES,
                ASSEMBLE_PIPE_BUFFER_BYTES,
                0,
                std::ptr::null(),
            )
        };
        if handle.is_null() || handle as isize == -1 {
            // SAFETY: plain last-error read after a failed create.
            let error = unsafe { GetLastError() };
            return Err(format!("create named pipe {path}: GetLastError {error}"));
        }
        // SAFETY: manual-reset event used as the overlapped signal
        // for this handle only; closed in Drop.
        let event = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
        if event.is_null() {
            // SAFETY: handle is valid here (checked above).
            unsafe {
                let _ = CloseHandle(HANDLE(handle));
            }
            // SAFETY: plain last-error read after a failed create.
            let error = unsafe { GetLastError() };
            return Err(format!(
                "create pipe event for {path}: GetLastError {error}"
            ));
        }
        Ok(Arc::new(Self {
            path,
            handle,
            event,
            cancelled: Arc::new(AtomicBool::new(false)),
        }))
    }

    fn cancelled_token(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.cancelled)
    }

    fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }
}

impl Drop for PipeServer {
    fn drop(&mut self) {
        // SAFETY: handles are valid until this once-only drop. Closing the
        // server handle without DisconnectNamedPipe preserves bytes still
        // buffered for the client; the reader drains them and then sees EOF.
        // DisconnectNamedPipe would discard that unread tail.
        unsafe {
            if !self.handle.is_null() && self.handle as isize != -1 {
                let _ = CloseHandle(HANDLE(self.handle));
            }
            if !self.event.is_null() {
                let _ = CloseHandle(HANDLE(self.event));
            }
        }
    }
}

struct PipeWriter {
    server: Arc<PipeServer>,
    overlapped: Box<PipeOverlapped>,
}

impl PipeWriter {
    fn connect(server: Arc<PipeServer>) -> Result<Self, String> {
        let mut writer = Self {
            overlapped: Box::new(PipeOverlapped {
                internal: 0,
                internal_high: 0,
                offset: 0,
                offset_high: 0,
                event: server.event,
            }),
            server,
        };
        writer.connect_wait()?;
        Ok(writer)
    }

    fn overlapped_ptr(&mut self) -> *mut c_void {
        &mut *self.overlapped as *mut PipeOverlapped as *mut c_void
    }

    fn cancel_pending(&mut self) {
        // SAFETY: cancelling our own pending overlapped op on our own
        // handle; the caller immediately abandons the operation.
        unsafe {
            CancelIoEx(
                self.server.handle,
                &*self.overlapped as *const PipeOverlapped as *const c_void,
            );
        }
    }

    fn connect_wait(&mut self) -> Result<(), String> {
        // SAFETY: the overlapped block is boxed in self and outlives
        // the call; its event is this pipe's signal event.
        unsafe {
            ResetEvent(self.overlapped.event);
            if ConnectNamedPipe(self.server.handle, self.overlapped_ptr()) != 0 {
                return Ok(());
            }
            let error = GetLastError();
            if error == ERROR_PIPE_CONNECTED {
                return Ok(());
            }
            if error != ERROR_IO_PENDING {
                return Err(format!(
                    "connect named pipe {}: GetLastError {error}",
                    self.server.path
                ));
            }
        }
        loop {
            if self.server.is_cancelled() {
                self.cancel_pending();
                return Err(format!("named pipe {} cancelled", self.server.path));
            }
            let waited = unsafe { WaitForSingleObject(self.server.event, 50) };
            if waited == WAIT_OBJECT_0 {
                let mut transferred = 0u32;
                // SAFETY: overlapped block still owned by self.
                let done = unsafe {
                    GetOverlappedResult(
                        self.server.handle,
                        &*self.overlapped as *const PipeOverlapped as *const c_void,
                        &mut transferred,
                        0,
                    )
                };
                if done != 0 {
                    return Ok(());
                }
                // SAFETY: plain last-error read after a failed wait.
                let error = unsafe { GetLastError() };
                if error == ERROR_IO_PENDING {
                    continue;
                }
                return Err(format!(
                    "connect named pipe {}: GetLastError {error}",
                    self.server.path
                ));
            }
            if waited != WAIT_TIMEOUT {
                return Err(format!(
                    "wait for pipe {} connect: unexpected {waited:#x}",
                    self.server.path
                ));
            }
        }
    }

    fn wait_completion(&mut self) -> Result<u32, String> {
        loop {
            if self.server.is_cancelled() {
                self.cancel_pending();
                return Err(format!("named pipe {} cancelled", self.server.path));
            }
            let waited = unsafe { WaitForSingleObject(self.server.event, 50) };
            if waited == WAIT_OBJECT_0 {
                let mut transferred = 0u32;
                // SAFETY: overlapped block still owned by self.
                let done = unsafe {
                    GetOverlappedResult(
                        self.server.handle,
                        &*self.overlapped as *const PipeOverlapped as *const c_void,
                        &mut transferred,
                        0,
                    )
                };
                if done != 0 {
                    return Ok(transferred);
                }
                // SAFETY: plain last-error read after a failed wait.
                let error = unsafe { GetLastError() };
                if error == ERROR_IO_PENDING {
                    continue;
                }
                return Err(format!(
                    "write named pipe {}: GetLastError {error}",
                    self.server.path
                ));
            }
            if waited != WAIT_TIMEOUT {
                return Err(format!(
                    "wait for pipe {} write: unexpected {waited:#x}",
                    self.server.path
                ));
            }
        }
    }

    fn write_all(&mut self, mut data: &[u8]) -> Result<(), String> {
        while !data.is_empty() {
            if self.server.is_cancelled() {
                return Err(format!("named pipe {} cancelled", self.server.path));
            }
            let chunk = &data[..data.len().min(ASSEMBLE_PIPE_BUFFER_BYTES as usize)];
            let mut written = 0u32;
            // SAFETY: chunk borrows live for the call; the overlapped
            // block is owned by self; a pending completion is awaited
            // in wait_completion before the block is reused.
            let ok = unsafe {
                ResetEvent(self.overlapped.event);
                WriteFile(
                    self.server.handle,
                    chunk.as_ptr() as *const c_void,
                    chunk.len() as u32,
                    &mut written,
                    self.overlapped_ptr(),
                )
            };
            if ok == 0 {
                // SAFETY: plain last-error read after a failed write.
                let error = unsafe { GetLastError() };
                if error == ERROR_IO_PENDING {
                    written = self.wait_completion()?;
                } else {
                    return Err(format!(
                        "write named pipe {}: GetLastError {error}",
                        self.server.path
                    ));
                }
            }
            if written == 0 {
                return Err(format!("write named pipe {}: 0 bytes", self.server.path));
            }
            data = &data[written as usize..];
        }
        Ok(())
    }
}

impl std::io::Write for PipeWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.write_all(buf)
            .map(|()| buf.len())
            .map_err(std::io::Error::other)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// One feeder: writes one mux input from RAM into its pipe.
type PipeFeeder = Box<dyn FnOnce(&mut BufWriter<PipeWriter>) -> Result<(), String> + Send>;

/// Feeder for the child's stdin (`pipe:0` input). Needed for the
/// single-session AV1/HEVC stream: the MP4 demuxer seeks between
/// fragments, which fails on a named-pipe *file* (reported seekable,
/// seek returns EINVAL mid-stream) but works on stdin, which FFmpeg
/// knows is a pure stream.
type StdinFeeder =
    Box<dyn FnOnce(&mut BufWriter<std::process::ChildStdin>) -> Result<(), String> + Send>;

/// Best-effort I/O priority for the mux child: `IoPriorityVeryLow`
/// via the (stable since Windows 8) `ProcessIoPriority` info class.
/// Any failure is ignored — the below-normal class already yields.
fn try_lower_io_priority(pid: u32) {
    const PROCESS_SET_INFORMATION: u32 = 0x0200;
    const PROCESS_IO_PRIORITY_CLASS: u32 = 33;
    const IO_PRIORITY_VERY_LOW: u32 = 0;
    // SAFETY: the handle is checked for null and closed exactly once;
    // the info buffer outlives the call.
    unsafe {
        let handle = OpenProcess(PROCESS_SET_INFORMATION, 0, pid);
        if handle.is_null() {
            return;
        }
        let priority = IO_PRIORITY_VERY_LOW;
        NtSetInformationProcess(
            handle,
            PROCESS_IO_PRIORITY_CLASS,
            &priority as *const u32 as *const c_void,
            std::mem::size_of::<u32>() as u32,
        );
        let _ = CloseHandle(HANDLE(handle));
    }
}

struct MuxOutcome {
    status: Option<std::process::ExitStatus>,
    stderr_tail: String,
    writer_error: Option<String>,
    error: Option<String>,
}

/// Runs the final mux at below-normal priority: spawns FFmpeg with
/// every input backed by a pipe feeder thread, drains stderr into a
/// bounded tail (never a whole `output()` capture), and joins the
/// feeders — cancelling any still blocked once the child is gone.
fn run_mux(
    ffmpeg_path: &str,
    args: &[String],
    jobs: Vec<(Arc<PipeServer>, PipeFeeder)>,
    stdin_job: Option<StdinFeeder>,
) -> MuxOutcome {
    let cancel_tokens: Vec<Arc<AtomicBool>> = jobs
        .iter()
        .map(|(server, _)| server.cancelled_token())
        .collect();
    let mut command = cutgut::ffmpeg::below_normal_command(ffmpeg_path);
    command
        .args(args)
        .stdin(if stdin_job.is_some() {
            std::process::Stdio::piped()
        } else {
            std::process::Stdio::null()
        })
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped());
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            return MuxOutcome {
                status: None,
                stderr_tail: String::new(),
                writer_error: None,
                error: Some(error.to_string()),
            };
        }
    };
    try_lower_io_priority(child.id());
    let stderr_thread = child.stderr.take().map(|mut stderr| {
        std::thread::spawn(move || {
            let mut tail: Vec<u8> = Vec::new();
            let mut buf = [0u8; 8192];
            loop {
                match stderr.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        tail.extend_from_slice(&buf[..n]);
                        if tail.len() > 64 * 1024 {
                            tail.drain(..tail.len() - 64 * 1024);
                        }
                    }
                }
            }
            tail
        })
    });
    let mut handles = Vec::new();
    if let Some(feeder) = stdin_job {
        if let Some(stdin) = child.stdin.take() {
            handles.push(std::thread::spawn(move || {
                let mut buffered =
                    BufWriter::with_capacity(ASSEMBLE_PIPE_BUFFER_BYTES as usize, stdin);
                feeder(&mut buffered)?;
                buffered.flush().map_err(|error| error.to_string())
            }));
        }
    }
    for (server, feeder) in jobs {
        handles.push(std::thread::spawn(move || {
            let writer = PipeWriter::connect(server)?;
            let mut buffered =
                BufWriter::with_capacity(ASSEMBLE_PIPE_BUFFER_BYTES as usize, writer);
            feeder(&mut buffered)?;
            buffered.flush().map_err(|error| error.to_string())
        }));
    }
    let wait_result = child.wait();
    let mux_succeeded = wait_result.as_ref().is_ok_and(|status| status.success());
    // A successful FFmpeg run has reached EOF on every input. Let each feeder
    // finish and flush naturally before joining it: cancelling a still-running
    // audio feeder here can discard the tail of a track. Only a failed mux
    // needs cancellation to unblock writers whose reader has gone away.
    if !mux_succeeded {
        for token in &cancel_tokens {
            token.store(true, Ordering::SeqCst);
        }
    }
    let mut writer_error: Option<String> = None;
    for handle in handles {
        match handle.join() {
            Ok(Ok(())) => {}
            Ok(Err(error)) => {
                if writer_error.is_none() {
                    writer_error = Some(error);
                }
            }
            Err(_) => {
                if writer_error.is_none() {
                    writer_error = Some("pipe writer panicked".to_string());
                }
            }
        }
    }
    let stderr_tail = stderr_thread
        .and_then(|handle| handle.join().ok())
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .unwrap_or_default();
    match wait_result {
        Ok(status) => MuxOutcome {
            status: Some(status),
            stderr_tail,
            writer_error,
            error: None,
        },
        Err(error) => MuxOutcome {
            status: None,
            stderr_tail,
            writer_error,
            error: Some(error.to_string()),
        },
    }
}

/// Publishes a recorder manifest without exposing a partially written JSON
/// file to the gallery. `persist` replaces the destination with a rename on
/// Windows; the temporary file lives in the same directory.
fn write_manifest_atomic(path: &Path, text: &str) -> std::io::Result<()> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
    std::io::Write::write_all(temporary.as_file_mut(), text.as_bytes())?;
    std::io::Write::flush(temporary.as_file_mut())?;
    temporary
        .persist(path)
        .map(|_| ())
        .map_err(|error| error.error)
}

struct AudioAnalysisSource {
    track_index: usize,
    role: String,
    blocks: Arc<Vec<clipcap::PcmBlock>>,
    windows: Vec<(i64, i64)>,
    sample_rate: u32,
    channels: u16,
}

/// Measure one track sequentially, after the RAM snapshot and before the
/// single AAC encode. `run_mux` applies the same below-normal CPU and I/O
/// priorities as normal assembly. No PCM is analyzed on a capture thread.
fn normalize_analyzed_track(
    ffmpeg_path: &str,
    source: AudioAnalysisSource,
) -> Option<(usize, String)> {
    let pipe = match PipeServer::create("audio-loudnorm", source.windows.len() as u128) {
        Ok(pipe) => pipe,
        Err(error) => {
            engine_log(&format!(
                "audio loudnorm {} skipped: measurement pipe: {error}",
                source.role
            ));
            return None;
        }
    };
    let args = clipcap::loudnorm_probe_args(
        &PathBuf::from(pipe.path.clone()),
        source.sample_rate,
        source.channels,
        &source.role,
    );
    let blocks_for_feed = Arc::clone(&source.blocks);
    let windows_for_feed = source.windows.clone();
    let outcome = run_mux(
        ffmpeg_path,
        &args,
        vec![(
            pipe,
            Box::new(move |out| {
                clipcap::render_pcm_blocks_windows(
                    &blocks_for_feed,
                    &windows_for_feed,
                    source.sample_rate,
                    source.channels,
                    &mut *out,
                )
                .map_err(|error| format!("render audio normalization: {error}"))
            }),
        )],
        None,
    );
    if outcome.error.is_some()
        || outcome.writer_error.is_some()
        || !outcome.status.is_some_and(|status| status.success())
    {
        engine_log(&format!(
            "audio loudnorm {} skipped: measurement failed: {}{}",
            source.role,
            outcome.stderr_tail,
            outcome.error.unwrap_or_default()
        ));
        return None;
    }
    let Some(measured) = clipcap::parse_loudnorm_output(&outcome.stderr_tail) else {
        engine_log(&format!(
            "audio loudnorm {} skipped: silent/unmeasurable input (requires > -60 LUFS)",
            source.role
        ));
        return None;
    };
    engine_log(&format!(
        "audio loudnorm {}: input_I={:.2} LUFS, input_TP={:.2} dBTP, input_LRA={:.2} LU; target_I={} LUFS",
        source.role,
        measured.input_i,
        measured.input_tp,
        measured.input_lra,
        clipcap::loudnorm_target(&source.role)
    ));
    Some((
        source.track_index,
        clipcap::loudnorm_filter(&source.role, &measured, source.sample_rate),
    ))
}

/// Chooses the application with the longest total foreground time inside
/// the actual clip windows. A sample remains active until the next sample;
/// the fallback covers time before the first observation and clips with no
/// usable history. Restart gaps are not windows, so they never earn time.
fn clip_label_from_samples(
    samples: &[ForegroundSample],
    windows: &[(i64, i64)],
    fallback: &str,
) -> String {
    fn add_duration(totals: &mut Vec<(String, i64)>, label: &str, duration: i64) {
        if duration <= 0 || label.is_empty() {
            return;
        }
        if let Some((_, total)) = totals.iter_mut().find(|(candidate, _)| candidate == label) {
            *total += duration;
        } else {
            totals.push((label.to_string(), duration));
        }
    }

    // The label history must never name a clip after CutGut's own
    // window (focusing the editor to press the hotkey): those samples
    // are dropped so the previous game/app keeps owning that time.
    let mut ordered: Vec<&ForegroundSample> = samples
        .iter()
        .filter(|sample| {
            let label = sample.label.trim();
            !label.is_empty() && !super::is_own_app_label(label)
        })
        .collect();
    ordered.sort_by_key(|sample| sample.at_us);
    let mut totals: Vec<(String, i64)> = Vec::new();
    for &(window_start, window_end) in windows {
        if window_end <= window_start {
            continue;
        }
        let mut cursor = window_start;
        let mut current_label = fallback;
        for sample in &ordered {
            if sample.at_us <= cursor {
                current_label = &sample.label;
            } else {
                break;
            }
        }
        for sample in &ordered {
            if sample.at_us <= cursor {
                continue;
            }
            if sample.at_us >= window_end {
                break;
            }
            add_duration(&mut totals, current_label, sample.at_us - cursor);
            cursor = sample.at_us;
            current_label = &sample.label;
        }
        add_duration(&mut totals, current_label, window_end - cursor);
    }

    let mut best_label = fallback.to_string();
    let mut best_duration = 0;
    for (label, duration) in totals {
        if duration > best_duration {
            best_duration = duration;
            best_label = label;
        }
    }
    best_label
}

pub(super) fn assemble_clip(shared: Arc<Shared>) {
    // Track (role, label) pairs come from the audio manager registry:
    // it also remembers tracks that stopped recently, whose blocks are
    // still inside the clip window.
    let known_tracks = shared.audio.lock().unwrap().known.clone();
    let snapshot = {
        let guard = shared.engine.lock().unwrap();
        guard.as_ref().map(|engine| {
            (
                engine.config.clone(),
                engine.codec.clone(),
                engine.label_at_start.clone(),
                engine.monitor_idx,
                known_tracks,
            )
        })
    };
    let Some((config, codec, start_label, current_monitor, tracks)) = snapshot else {
        warn("clip requested before the recorder was ready");
        return;
    };
    // Close the foreground history at the press, before waiting for the
    // final bundle. A later Alt-Tab during assembly must not relabel it.
    record_foreground_sample(
        &shared,
        unix_micros_now(),
        (config.effective_clip_seconds() as i64 + 5) * 1_000_000,
    );
    // Let the bundle containing the press moment seal (at most ~0.5 s),
    // so the clip really ends at the press instead of up to a bundle
    // early. Bundles only enter the buffer sealed; wait until a newer
    // index appears than the newest seen at the press.
    let counter_at_press = shared.next_video_index.load(Ordering::SeqCst);
    if counter_at_press > 0 {
        let deadline = std::time::Instant::now() + Duration::from_millis(750);
        while std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
            if shared.next_video_index.load(Ordering::SeqCst) > counter_at_press {
                break;
            }
        }
    }
    // Snapshot the sealed bundles (Arc payloads — the snapshot stays
    // valid even while the reader prunes the live buffer) and pick the
    // newest `clip_seconds` worth of indices.
    let bundles: Vec<VideoBundle> = shared
        .video_bundles
        .lock()
        .unwrap()
        .iter()
        .cloned()
        .collect();
    // Only sessions that ended in error (access lost, unexpected
    // exit) lose their final bundle — it may be truncated on the
    // pipe. Cleanly ended sessions (monitor switch, Smart Idle
    // Pause, stop) keep theirs, so the last half second before an
    // alt-tab is not cut from the clip.
    let session_starts = shared.session_starts.lock().unwrap().clone();
    let failed_starts = shared.failed_session_starts.lock().unwrap().clone();
    let av1 = clipcap::is_av1_codec(&codec);
    let picked = pick_bundles(
        bundles,
        &session_starts,
        &failed_starts,
        config.effective_clip_seconds(),
        av1,
    );
    if picked.is_empty() {
        warn("not enough buffered footage yet — let the buffer fill for a few seconds");
        return;
    }
    let picked_indices: Vec<u64> = picked.iter().map(|bundle| bundle.index).collect();
    let seconds = ((picked.len() as u32) / clipcap::SEGMENTS_PER_SECOND).max(1);
    // The last picked bundle's sealed end is the wall-clock end of the
    // clip. It anchors the fallback window instead of an arbitrary
    // "now" sampled by the assembly thread.
    let end_us = picked
        .last()
        .map(|bundle| bundle.end_us)
        .unwrap_or_else(unix_micros_now);
    let fallback_start_us = picked
        .first()
        .map(|bundle| bundle.start_us)
        .unwrap_or_else(|| end_us - picked.len() as i64 * clipcap::SEGMENT_US);
    // Audio is cut per picked bundle against its sealed wall-clock
    // span: a restart gap inside the picked range (the capture session
    // died and respawned seconds later, so the bundles cover more
    // wall time than their summed duration) is skipped instead of
    // shifting the sound ahead of the picture by the gap's length.
    // The first picked bundle's start remains the fallback anchor for
    // any bundle whose timing never sealed.
    let timings = shared.segment_timings.lock().unwrap().clone();
    let windows = clipcap::segment_windows(&picked_indices, &timings, fallback_start_us);
    let gaps = windows
        .windows(2)
        .filter(|pair| pair[1].0 > pair[0].1)
        .count();
    let union_start_us = windows.first().map(|w| w.0).unwrap_or(fallback_start_us);
    let union_end_us = windows.last().map(|w| w.1).unwrap_or(end_us);

    let foreground_samples = shared.foreground_samples.lock().unwrap().clone();
    let fallback_label = if start_label.trim().is_empty() || super::is_own_app_label(&start_label) {
        "Desktop"
    } else {
        start_label.as_str()
    };
    let label_raw = clip_label_from_samples(&foreground_samples, &windows, fallback_label);
    let label_raw = if label_raw.is_empty() {
        fallback_label.to_string()
    } else if label_raw.eq_ignore_ascii_case("explorer") {
        "Desktop".to_string()
    } else {
        label_raw
    };
    let label = clipcap::sanitize_label(&label_raw);
    let source_kind = if label == "Desktop" {
        "desktop"
    } else {
        "game"
    };
    let now = chrono::Local::now();
    let stamp = now.format("%Y%m%d-%H%M%S").to_string();
    // NVIDIA-style layout: one subfolder per game/app inside the clips
    // folder, unless the user turned organization off.
    let dir = if config.organize_by_app {
        Path::new(&config.clips_dir).join(&label)
    } else {
        PathBuf::from(&config.clips_dir)
    };
    if let Err(error) = std::fs::create_dir_all(&dir) {
        fail(format!("clips dir: {error}"));
        return;
    }
    let extension = config.container.extension();
    let final_path = dir.join(format!("{label}_{stamp}_{seconds}s.{extension}"));
    // Unique temp names: two presses within the same second must not race
    // on the same intermediate files.
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let part_path = dir.join(format!(
        "{label}_{stamp}_{seconds}s-{unique}.{extension}.part"
    ));
    // Feed the mux straight from RAM over named pipes (one continuous
    // stream per input) so assembly writes no bundle/track files:
    // H.264 is one concatenated TS stream; single-session AV1/HEVC
    // is one fMP4 stream (header once, fragments back-to-back);
    // multi-session AV1/HEVC falls back to per-session chunk files
    // behind an HLS playlist in a scratch dir (see the branch).
    let mut jobs: Vec<(Arc<PipeServer>, PipeFeeder)> = Vec::new();
    let mut stdin_job: Option<StdinFeeder> = None;
    let mut temp_dir: Option<PathBuf> = None;
    let cleanup_temp = |dir: &Path| {
        let _ = std::fs::remove_dir_all(dir);
    };
    let input_result: Result<PathBuf, String> = (|| {
        if av1 {
            let chunks = group_av1_chunks(&picked)?;
            if chunks.len() == 1 {
                // Single session (the common case, even for
                // minutes-long clips): one continuous fMP4 stream —
                // session header, then every fragment back-to-back —
                // fed on stdin (`pipe:0`): the MP4 demuxer seeks
                // between fragments, which a named-pipe file reports
                // as seekable and then fails with EINVAL mid-stream.
                // No playlist, no files.
                let chunk = chunks.into_iter().next().expect("one chunk");
                stdin_job = Some(Box::new(move |out| {
                    out.write_all(&chunk.header)
                        .map_err(|error| error.to_string())?;
                    for bundle in &chunk.bundles {
                        out.write_all(&bundle.data)
                            .map_err(|error| error.to_string())?;
                    }
                    Ok(())
                }));
                Ok(PathBuf::from("pipe:0"))
            } else {
                // Sessions spliced together: the HLS demuxer resolves
                // segment URIs against the playlist directory, so pipe
                // paths in a playlist never reach the pipe. Multi-
                // session clips therefore write one chunk file per
                // session (one continuous buffered write each — a
                // handful of files instead of one per bundle) plus a
                // playlist referencing them by name.
                let dir = Path::new(&config.ring_dir)
                    .join(format!("assemble-{}-{unique}", std::process::id()));
                std::fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
                temp_dir = Some(dir.clone());
                let mut inits: Vec<(u64, String)> = Vec::new();
                let mut playlist_chunks: Vec<(u64, String, f64)> = Vec::new();
                for chunk in &chunks {
                    let init_name = format!("init-{}.mp4", chunk.session_start);
                    std::fs::write(dir.join(&init_name), chunk.header.as_slice())
                        .map_err(|error| error.to_string())?;
                    let chunk_name = format!("chunk-{}.mp4", chunk.session_start);
                    let mut file = BufWriter::with_capacity(
                        ASSEMBLE_PIPE_BUFFER_BYTES as usize,
                        std::fs::File::create(dir.join(&chunk_name))
                            .map_err(|error| error.to_string())?,
                    );
                    file.write_all(&chunk.header)
                        .map_err(|error| error.to_string())?;
                    for bundle in &chunk.bundles {
                        file.write_all(&bundle.data)
                            .map_err(|error| error.to_string())?;
                    }
                    file.flush().map_err(|error| error.to_string())?;
                    inits.push((chunk.session_start, init_name));
                    playlist_chunks.push((chunk.first_index, chunk_name, chunk.duration_secs));
                }
                let playlist_path =
                    dir.join(format!("playlist-{}-{unique}.m3u8", std::process::id()));
                std::fs::write(
                    &playlist_path,
                    clipcap::hls_playlist_chunk_text(&playlist_chunks, &inits),
                )
                .map_err(|error| error.to_string())?;
                Ok(playlist_path)
            }
        } else {
            let video_pipe = PipeServer::create("video", unique)?;
            let path = video_pipe.path.clone();
            let feed_bundles = picked.clone();
            jobs.push((
                video_pipe,
                Box::new(move |out| {
                    for bundle in &feed_bundles {
                        out.write_all(&bundle.data)
                            .map_err(|error| error.to_string())?;
                    }
                    Ok(())
                }),
            ));
            Ok(PathBuf::from(path))
        }
    })();
    let input_path = match input_result {
        Ok(path) => path,
        Err(error) => {
            if let Some(dir) = &temp_dir {
                cleanup_temp(dir);
            }
            fail(format!("prepare clip feed: {error}"));
            return;
        }
    };
    // One pipe feeder per audio role: the PCM blocks render onto the
    // picked bundles' wall-clock windows (concatenated in bundle
    // order) straight into the pipe — no raw track files. The renderer
    // pads missing tail samples with silence, so every feeder writes the
    // full clip window even when a device stopped early. Raw tracks are
    // always s16le; ffmpeg turns them into AAC while the video itself is
    // stream-copied.
    let mut raw_tracks: Vec<RawAudioTrack> = Vec::new();
    let mut rendered_roles: Vec<(String, String)> = Vec::new();
    let mut analysis_sources: Vec<AudioAnalysisSource> = Vec::new();
    for (role, track_label) in &tracks {
        // Keep only Arc handles while holding the manager/deque locks. The
        // owned PCM copy is made after the guard is released, so assembly
        // cannot stall a WASAPI writer and turn that stall into silence.
        let all_blocks = { shared.audio.lock().unwrap().blocks_snapshot(role) };
        let blocks = clipcap::pcm_track_blocks(&all_blocks, union_start_us, union_end_us);
        let Some(first) = blocks.first() else {
            continue;
        };
        let sample_rate = first.sample_rate;
        let channels = first.channels;
        let pipe = match PipeServer::create("audio", unique) {
            Ok(pipe) => pipe,
            Err(error) => {
                if let Some(dir) = &temp_dir {
                    cleanup_temp(dir);
                }
                fail(format!("audio pipe {role}: {error}"));
                return;
            }
        };
        raw_tracks.push(RawAudioTrack {
            path: PathBuf::from(pipe.path.clone()),
            sample_rate,
            channels,
            title: track_label.clone(),
        });
        rendered_roles.push((role.clone(), track_label.clone()));
        let blocks = Arc::new(blocks);
        if config.assembly_loudnorm {
            analysis_sources.push(AudioAnalysisSource {
                track_index: raw_tracks.len() - 1,
                role: role.clone(),
                blocks: Arc::clone(&blocks),
                windows: windows.clone(),
                sample_rate,
                channels,
            });
        }
        let windows_for_feed = windows.clone();
        let role_for_feed = role.clone();
        let blocks_for_feed = Arc::clone(&blocks);
        jobs.push((
            pipe,
            Box::new(move |out| {
                clipcap::render_pcm_blocks_windows(
                    &blocks_for_feed,
                    &windows_for_feed,
                    sample_rate,
                    channels,
                    &mut *out,
                )
                .map_err(|error| format!("render audio {role_for_feed}: {error}"))
            }),
        ));
    }
    // Capture-time scaling normally keeps every bundle at the buffer
    // target size; if a session could not be measured and the picked
    // range still spans two coded sizes, normalize by re-encoding to
    // the first bundle's size instead of stream-copying a mid-stream
    // resolution change into the file.
    let picked_dims: Vec<(u32, u32)> = picked
        .iter()
        .map(|bundle| (bundle.width, bundle.height))
        .collect();
    let mixed_target = clipcap::mixed_resolution_target(&picked_dims);
    let mut audio_filters: Vec<(usize, String)> = analysis_sources
        .into_iter()
        .filter_map(|source| normalize_analyzed_track(&config.ffmpeg_path, source))
        .collect();
    audio_filters.sort_by_key(|(index, _)| *index);
    let mut args = match mixed_target {
        Some((width, height)) => {
            engine_log(&format!(
                "clip spans resolutions {picked_dims:?}; re-encoding scaled to {width}x{height}"
            ));
            clipcap::clip_assemble_args_scaled_with_container(
                &input_path,
                &part_path,
                &label,
                &raw_tracks,
                &clipcap::ClipReencode {
                    codec: codec.clone(),
                    bitrate_mbps: config.effective_bitrate_mbps(),
                    fps: config.effective_fps(),
                    width,
                    height,
                },
                config.container,
            )
        }
        None => clipcap::clip_assemble_args_with_container(
            &input_path,
            &part_path,
            &label,
            &raw_tracks,
            config.container,
        ),
    };
    clipcap::append_loudnorm_args(&mut args, &audio_filters);
    engine_log(&format!(
        "clip window {union_start_us}..{union_end_us} us ({} audio track(s), {gaps} restart gap(s) skipped, below-normal-priority pipe-fed mux, loudnorm filters {}); {}",
        audio_filters.len(),
        raw_tracks.len(),
        args.join(" ")
    ));
    let outcome = run_mux(&config.ffmpeg_path, &args, jobs, stdin_job);
    if let Some(dir) = &temp_dir {
        cleanup_temp(dir);
    }
    let mux_ok = outcome.error.is_none()
        && outcome.writer_error.is_none()
        && outcome.status.is_some_and(|status| status.success())
        && part_path.is_file();
    if mux_ok {
        if let Err(error) = std::fs::rename(&part_path, &final_path) {
            fail(format!("finalize clip: {error}"));
            let _ = std::fs::remove_file(&part_path);
            return;
        }
        let ended = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let (manifest_width, manifest_height) = mixed_target
            .or_else(|| {
                picked_dims
                    .iter()
                    .copied()
                    .find(|(width, height)| *width > 0 && *height > 0)
            })
            .unwrap_or((0, 0));
        let manifest = ClipManifest {
            label: label.clone(),
            source_kind: source_kind.to_string(),
            monitor_idx: current_monitor,
            width: manifest_width,
            height: manifest_height,
            fps: config.effective_fps(),
            encoder: codec,
            seconds,
            started_unix: ended - seconds as i64,
            ended_unix: ended,
            tracks: rendered_roles
                .iter()
                .enumerate()
                .map(|(index, (role, track_label))| ClipTrack {
                    role: role.clone(),
                    label: track_label.clone(),
                    stream_index: index,
                })
                .collect(),
        };
        let manifest_path = final_path.with_extension("cutgut.json");
        if let Ok(text) = serde_json::to_string_pretty(&manifest) {
            if let Err(error) = write_manifest_atomic(&manifest_path, &text) {
                engine_log(&format!(
                    "could not write sidecar {}: {error}",
                    manifest_path.display()
                ));
            }
        }
        emit(serde_json::json!({
            "event": "clip_ready",
            "path": final_path.to_string_lossy(),
            "seconds": seconds,
        }));
    } else {
        let _ = std::fs::remove_file(&part_path);
        // Report every signal: a feeder error alone ("cancelled")
        // hides why FFmpeg exited, and its stderr says why.
        let mut parts: Vec<String> = Vec::new();
        if let Some(error) = outcome.error {
            parts.push(error);
        }
        if let Some(last) = outcome.stderr_tail.lines().last() {
            if !last.is_empty() {
                parts.push(last.to_string());
            }
        }
        if let Some(writer_error) = outcome.writer_error {
            parts.push(writer_error);
        }
        let detail = parts.join(" | ");
        fail(format!("clip assembly failed: {detail}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bundle(index: u64, session_start: u64, start_us: i64, av1: bool) -> VideoBundle {
        VideoBundle {
            index,
            start_us,
            end_us: start_us + clipcap::SEGMENT_US,
            session_start,
            width: 1920,
            height: 1080,
            header: av1.then(|| Arc::new(vec![session_start as u8; 8])),
            data: Arc::new(vec![0u8; 16]),
        }
    }

    /// Smart Idle Pause cycle: session A captures, capture pauses for
    /// a minute (no bundles), session B wakes and captures. A clip
    /// spanning the wake must splice B onto A: A ended cleanly, so
    /// its final bundle stays in the clip; the wall-clock gap is
    /// skipped by the per-bundle windows (audio never stretches over
    /// the sleep), and every AV1 bundle carries its own session's
    /// header.
    #[test]
    fn pick_bundles_splices_across_idle_pause_cycle() {
        let t0 = 1_000_000_000i64;
        let mut bundles = Vec::new();
        for index in 0..=5u64 {
            bundles.push(bundle(
                index,
                0,
                t0 + index as i64 * clipcap::SEGMENT_US,
                true,
            ));
        }
        for index in 6..=9u64 {
            let start = t0 + 60_000_000 + (index - 6) as i64 * clipcap::SEGMENT_US;
            bundles.push(bundle(index, 6, start, true));
        }
        let timings: Vec<clipcap::SegmentTiming> = bundles
            .iter()
            .map(|bundle| clipcap::SegmentTiming {
                index: bundle.index,
                start_us: bundle.start_us,
                end_us: bundle.end_us,
            })
            .collect();
        let picked = pick_bundles(bundles, &[0, 6], &[], 8, true);
        let indices: Vec<u64> = picked.iter().map(|bundle| bundle.index).collect();
        // Clean idle pause: every bundle fits, including A's final (5)
        // — nothing is truncated at the session boundary.
        assert_eq!(indices, vec![0, 1, 2, 3, 4, 5, 6, 7, 8, 9]);
        // Per-session headers ride along for the fMP4 rebuild.
        for bundle in &picked {
            let header = bundle.header.as_ref().expect("av1 bundle header");
            assert!(
                header
                    .iter()
                    .all(|byte| *byte == bundle.session_start as u8),
                "bundle {} carries another session's header",
                bundle.index
            );
        }
        // Windows keep the clip's own timeline: ten half-seconds,
        // with the ~57 s sleep gap between the sessions skipped by
        // the windows instead of rendered into the audio.
        let windows = clipcap::segment_windows(&indices, &timings, t0);
        assert_eq!(windows.len(), 10);
        let total: i64 = windows.iter().map(|(start, end)| end - start).sum();
        assert_eq!(total, 10 * clipcap::SEGMENT_US);
        assert!(windows[6].0 - windows[5].1 > 50_000_000);
    }

    #[test]
    fn pick_bundles_drops_only_failed_session_finals() {
        let t0 = 1_000_000_000i64;
        let make = |failed: &[u64]| {
            let bundles: Vec<VideoBundle> = (0..10u64)
                .map(|index| {
                    bundle(
                        index,
                        if index < 6 { 0 } else { 6 },
                        t0 + index as i64 * clipcap::SEGMENT_US,
                        false,
                    )
                })
                .collect();
            pick_bundles(bundles, &[0, 6], failed, 60, false)
                .iter()
                .map(|bundle| bundle.index)
                .collect::<Vec<u64>>()
        };
        // Session A died in error: its final bundle (5) is the only
        // one excluded; the successor session is untouched.
        assert_eq!(make(&[0]), vec![0, 1, 2, 3, 4, 6, 7, 8, 9]);
        // Session B (the latest) died in error with no successor yet:
        // its newest bundle (9) is excluded.
        assert_eq!(make(&[6]), vec![0, 1, 2, 3, 4, 5, 6, 7, 8]);
        // Both died: both finals excluded.
        assert_eq!(make(&[0, 6]), vec![0, 1, 2, 3, 4, 6, 7, 8]);
    }

    #[test]
    fn pick_bundles_h264_keeps_headerless_bundles() {
        let t0 = 1_000_000_000i64;
        let bundles: Vec<VideoBundle> = (0..4u64)
            .map(|index| bundle(index, 0, t0 + index as i64 * clipcap::SEGMENT_US, false))
            .collect();
        let picked = pick_bundles(bundles, &[0], &[], 60, false);
        let indices: Vec<u64> = picked.iter().map(|bundle| bundle.index).collect();
        // Single session: no final-bundle drop, and H.264 bundles
        // need no session header to be picked.
        assert_eq!(indices, vec![0, 1, 2, 3]);
    }

    #[test]
    fn clip_label_uses_longest_total_foreground_time() {
        let samples = vec![
            ForegroundSample {
                at_us: 0,
                pid: 10,
                label: "javaw".into(),
            },
            ForegroundSample {
                at_us: 55_000_000,
                pid: 20,
                label: "Gemini".into(),
            },
            ForegroundSample {
                at_us: 60_000_000,
                pid: 20,
                label: "Gemini".into(),
            },
        ];
        let windows = [(0, 60_000_000)];
        // The last foreground window is Gemini, but Minecraft owns 55 of
        // the 60 seconds and therefore must win the clip label.
        assert_eq!(
            clip_label_from_samples(&samples, &windows, "Gemini"),
            "javaw"
        );
    }

    #[test]
    fn clip_label_ignores_cutdown_gui_foreground_samples() {
        let samples = vec![
            ForegroundSample {
                at_us: 0,
                pid: 10,
                label: "Overwatch".into(),
            },
            ForegroundSample {
                at_us: 30_000_000,
                pid: 20,
                label: "cutgut-gui".into(),
            },
            ForegroundSample {
                at_us: 50_000_000,
                pid: 30,
                label: "Gemini".into(),
            },
        ];
        let windows = [(0, 60_000_000)];
        // CutGut's own window owns 20 s here, but must be dropped from
        // the candidate set: Overwatch keeps that span (50 s total) and
        // wins over Gemini's 10 s.
        assert_eq!(
            clip_label_from_samples(&samples, &windows, "cutgut-gui"),
            "Overwatch"
        );
        // If every observation is CutGut's own window, fall back to the
        // sanitized fallback instead of naming the clip cutgut-gui.
        let own_only = vec![ForegroundSample {
            at_us: 0,
            pid: 20,
            label: "cutgut-gui".into(),
        }];
        assert_eq!(
            clip_label_from_samples(&own_only, &windows, "Desktop"),
            "Desktop"
        );
    }

    #[test]
    fn pipe_close_preserves_unread_buffered_data() {
        use std::io::Write as _;

        const PAYLOAD_LEN: usize = ASSEMBLE_PIPE_BUFFER_BYTES as usize;
        let server =
            PipeServer::create("pipe-drain-test", 0x51a7).expect("create test pipe server");
        let path = server.path.clone();
        let writer_server = Arc::clone(&server);
        drop(server);
        let (done_tx, done_rx) = mpsc::channel();
        let writer = std::thread::spawn(move || {
            let result = (|| -> Result<(), String> {
                let pipe = PipeWriter::connect(writer_server)?;
                let mut buffered =
                    BufWriter::with_capacity(ASSEMBLE_PIPE_BUFFER_BYTES as usize, pipe);
                buffered
                    .write_all(&vec![0x5a; PAYLOAD_LEN])
                    .map_err(|error| error.to_string())?;
                buffered.flush().map_err(|error| error.to_string())?;
                drop(buffered);
                Ok(())
            })();
            let _ = done_tx.send(result);
        });

        // Open the client but do not read until the writer has finished.
        // The writer can fit this payload in the kernel pipe buffer;
        // disconnecting at that point must not throw the unread bytes away.
        let mut client = std::fs::File::open(&path).expect("open test pipe client");
        let result = done_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("writer did not finish");
        result.expect("pipe writer failed");
        writer.join().expect("pipe writer panicked");

        let mut received = Vec::new();
        let read_result = client.read_to_end(&mut received);
        assert!(
            read_result.is_ok(),
            "client read failed after writer close: {read_result:?}"
        );
        assert_eq!(received, vec![0x5a; PAYLOAD_LEN]);
    }

    #[test]
    fn av1_chunks_group_by_session_with_real_durations() {
        // A long clip must collapse to one chunk per capture session
        // (one header + fragments), not one file/pipe per bundle.
        let t0 = 1_000_000_000i64;
        let mut bundles = Vec::new();
        for index in 0..3u64 {
            bundles.push(bundle(
                index,
                0,
                t0 + index as i64 * clipcap::SEGMENT_US,
                true,
            ));
        }
        for index in 3..5u64 {
            bundles.push(bundle(
                index,
                3,
                t0 + 60_000_000 + (index - 3) as i64 * clipcap::SEGMENT_US,
                true,
            ));
        }
        let chunks = group_av1_chunks(&bundles).expect("grouped");
        assert_eq!(chunks.len(), 2);
        assert_eq!(chunks[0].bundles.len(), 3);
        assert_eq!(chunks[0].first_index, 0);
        assert_eq!(chunks[0].duration_secs, 1.5);
        assert!(chunks[0].header.iter().all(|byte| *byte == 0));
        assert_eq!(chunks[1].bundles.len(), 2);
        assert_eq!(chunks[1].first_index, 3);
        assert_eq!(chunks[1].duration_secs, 1.0);
        assert!(chunks[1].header.iter().all(|byte| *byte == 3));
        // A bundle whose session header never arrived cannot form a chunk.
        let headerless = vec![bundle(0, 0, t0, false)];
        assert!(group_av1_chunks(&headerless).is_err());
    }
}
