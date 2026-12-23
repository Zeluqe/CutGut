//! FFmpeg orchestration: encoder detection, argument building, encode with
//! strict size verification and retries, audio export, cleanup policies.

use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::i18n;
use crate::plan::{
    self, AudioPlan, AudioTrackMode, CropBox, Plan, SizeUnit, VideoCodec, VideoInfo,
};

pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// `BELOW_NORMAL_PRIORITY_CLASS`: the process runs only on scheduler
/// slack, so a game/encoder always wins the CPU first.
pub const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x0000_4000;

/// Creation flags for a background helper that must never compete
/// with the foreground app (clip assembly during gameplay): no
/// window, below-normal priority.
pub fn below_normal_creation_flags() -> u32 {
    CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS
}

/// Upper bound for a metadata probe; anything slower is a stuck filesystem.
const PROBE_TIMEOUT: Duration = Duration::from_secs(60);
const SUPPORT_PROBE_TIMEOUT: Duration = Duration::from_secs(10);
/// Upper bound for a lossless remux of a full clip.
const REMUX_TIMEOUT: Duration = Duration::from_secs(30 * 60);

pub fn command(program: &str) -> Command {
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut cmd = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// [`command`] at below-normal priority (see
/// [`below_normal_creation_flags`]).
pub fn below_normal_command(program: &str) -> Command {
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut cmd = command(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(below_normal_creation_flags());
    }
    cmd
}

/// Builds a command for a tool in `%SystemRoot%\System32` (curl, tar,
/// certutil, powershell), so a download never resolves its helper through a
/// writable PATH entry. Falls back to the bare program name when SystemRoot
/// is unavailable (or off Windows).
pub fn system32_command(program: &str) -> Command {
    #[cfg(windows)]
    {
        if let Some(root) = std::env::var_os("SystemRoot") {
            let path = PathBuf::from(root).join("System32").join(program);
            let mut cmd = Command::new(path);
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(CREATE_NO_WINDOW);
            return cmd;
        }
    }
    command(program)
}

/// The system curl, resolved from System32 on Windows (see
/// `system32_command`). Callers add their own `--proto`/`--max-filesize`.
pub fn curl_command() -> Command {
    #[cfg(windows)]
    {
        system32_command("curl.exe")
    }
    #[cfg(not(windows))]
    {
        command("curl")
    }
}

/// Directories of the per-user managed FFmpeg install, best first. On
/// Windows this is `%APPDATA%\CutGut\ffmpeg\bin`, then its parent; elsewhere
/// the XDG data dir equivalents (`$XDG_DATA_HOME/CutGut/ffmpeg/bin` or
/// `$HOME/.local/share/CutGut/ffmpeg/bin`).
fn managed_binary_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    #[cfg(windows)]
    {
        if let Some(appdata) = std::env::var_os("APPDATA") {
            let base = PathBuf::from(appdata).join("CutGut").join("ffmpeg");
            dirs.push(base.join("bin"));
            dirs.push(base);
        }
    }
    #[cfg(not(windows))]
    {
        let base = std::env::var_os("XDG_DATA_HOME")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME")
                    .filter(|value| !value.is_empty())
                    .map(|home| PathBuf::from(home).join(".local").join("share"))
            })
            .map(|data| data.join("CutGut").join("ffmpeg"));
        if let Some(base) = base {
            dirs.push(base.join("bin"));
            dirs.push(base);
        }
    }
    dirs
}

/// A helper binary sitting next to the running executable is trusted only in
/// portable mode, i.e. when the user dropped a `portable.txt` marker beside
/// it. A freshly downloaded CutGut.exe in a folder someone else prepared
/// must not pick up a planted `ffmpeg.exe` from that same folder.
fn portable_adjacent_allowed() -> bool {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join("portable.txt")))
        .map(|marker| marker.is_file())
        .unwrap_or(false)
}

fn find_binary(name: &str) -> Option<String> {
    let exe_name = if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    };

    // The managed install downloaded by the first-run setup wins over both a
    // copy beside the executable and the PATH, so a stale or planted build
    // cannot shadow the pinned one.
    for directory in managed_binary_dirs() {
        let candidate = directory.join(&exe_name);
        if candidate.is_file() {
            return Some(candidate.to_string_lossy().to_string());
        }
    }

    // A copy placed next to CutGut.exe is honoured only in portable mode
    // (see `portable_adjacent_allowed`); it lets users pick a lean/fast
    // FFmpeg build (a 200 MB static build costs ~0.5 s per spawn, which is
    // the whole seek latency).
    if portable_adjacent_allowed() {
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                let candidate = dir.join(&exe_name);
                if candidate.is_file() {
                    return Some(candidate.to_string_lossy().to_string());
                }
            }
        }
    }

    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            let candidate = dir.join(&exe_name);
            if candidate.is_file() {
                return Some(candidate.to_string_lossy().to_string());
            }
            let plain = dir.join(name);
            if plain.is_file() {
                return Some(plain.to_string_lossy().to_string());
            }
        }
    }

    None
}

/// Where a first-run setup should put a managed FFmpeg install so the
/// engine finds it: the first directory `managed_binary_dirs` searches.
pub fn managed_binary_dir() -> Option<PathBuf> {
    managed_binary_dirs().into_iter().next()
}

/// True when both binaries the engine needs can be found.
pub fn ffmpeg_available() -> bool {
    let custom = |key: &str| {
        std::env::var(key)
            .ok()
            .is_some_and(|path| Path::new(&path).is_file())
    };
    (custom("CUTGUT_FFMPEG") || find_binary("ffmpeg").is_some())
        && (custom("CUTGUT_FFPROBE") || find_binary("ffprobe").is_some())
}

pub fn ffmpeg_path() -> String {
    if let Ok(custom) = std::env::var("CUTGUT_FFMPEG") {
        if Path::new(&custom).is_file() {
            return custom;
        }
    }
    find_binary("ffmpeg").unwrap_or_else(|| "ffmpeg".into())
}

pub fn ffplay_path() -> String {
    find_binary("ffplay").unwrap_or_else(|| "ffplay".into())
}

pub fn ffprobe_path() -> String {
    if let Ok(custom) = std::env::var("CUTGUT_FFPROBE") {
        if Path::new(&custom).is_file() {
            return custom;
        }
    }
    find_binary("ffprobe").unwrap_or_else(|| "ffprobe".into())
}

pub fn run_process(program: &str, args: &[String]) -> Result<std::process::Output, String> {
    let mut cmd = command(program);
    cmd.args(args);
    cmd.output()
        .map_err(|e| format!("{} {program}: {e}", i18n::t("err_run_program")))
}

/// Per-stream output cap for ordinary probes: ffprobe metadata for a real
/// clip is kilobytes, so anything past this is a malfunctioning process
/// trying to fill RAM through a pipe nobody is parsing.
const DEFAULT_OUTPUT_CAP_BYTES: usize = 16 * 1024 * 1024;
/// Encoder/filter support probes only need the first lines of `-h` output.
const SUPPORT_OUTPUT_CAP_BYTES: usize = 1024 * 1024;
/// How long to wait for a drained pipe after the process already exited. A
/// grandchild inheriting the pipe can hold it open forever; the deadline
/// keeps that from hanging the worker that only wanted the exit status.
const OUTPUT_DRAIN_DEADLINE: Duration = Duration::from_millis(500);

/// Runs `program` and gives up after `timeout`, killing it first.
///
/// Plain [`run_process`] waits forever: a hung FFmpeg on a network share, a
/// disconnected drive or a stuck filter would block a worker thread (and the
/// encode job) until the app is closed. Output is drained on separate threads so
/// a chatty process can never deadlock on a full pipe.
pub fn run_process_timeout(
    program: &str,
    args: &[String],
    timeout: Duration,
) -> Result<Output, String> {
    run_process_timeout_capped(program, args, timeout, DEFAULT_OUTPUT_CAP_BYTES)
}

/// [`run_process_timeout`] with an explicit per-stream output cap. Readers
/// stop at `max_output_bytes` and the call fails instead of buffering an
/// unbounded stream; after the process exits they are collected with a short
/// deadline rather than joined unconditionally.
pub fn run_process_timeout_capped(
    program: &str,
    args: &[String],
    timeout: Duration,
    max_output_bytes: usize,
) -> Result<Output, String> {
    let mut cmd = command(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("{} {program}: {e}", i18n::t("err_run_program")))?;

    let reader = |pipe: Option<Box<dyn Read + Send>>| {
        pipe.map(|pipe| {
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let _ = tx.send(read_capped(pipe, max_output_bytes));
            });
            rx
        })
    };
    let stdout = reader(
        child
            .stdout
            .take()
            .map(|pipe| Box::new(pipe) as Box<dyn Read + Send>),
    );
    let stderr = reader(
        child
            .stderr
            .take()
            .map(|pipe| Box::new(pipe) as Box<dyn Read + Send>),
    );

    // Wait on a helper thread, so the call returns as soon as the deadline
    // passes instead of polling `try_wait` every few milliseconds.
    let pid = child.id();
    let (tx, rx) = std::sync::mpsc::channel();
    let waiter = std::thread::spawn(move || {
        let mut child = child;
        let status = child.wait();
        let _ = tx.send(status);
    });
    let status = match rx.recv_timeout(timeout) {
        Ok(Ok(status)) => status,
        Ok(Err(e)) => {
            let _ = waiter.join();
            return Err(format!("{}: {e}", i18n::t("err_wait_ffmpeg")));
        }
        Err(_) => {
            kill_pid(pid);
            let _ = waiter.join();
            // The reader threads are deliberately *not* joined: a grandchild can
            // still hold the inherited pipe open, and waiting for it here would
            // block exactly like the call that just timed out. They exit on EOF.
            return Err(format!(
                "{} ({} s)",
                i18n::t("err_timeout"),
                timeout.as_secs()
            ));
        }
    };

    let stdout = collect_output(stdout)?;
    let stderr = collect_output(stderr)?;
    Ok(Output {
        status,
        stdout,
        stderr,
    })
}

/// Reads a pipe to EOF, failing as soon as more than `limit` bytes arrive
/// instead of buffering the whole stream in RAM.
fn read_capped(mut pipe: Box<dyn Read + Send>, limit: usize) -> Result<Vec<u8>, String> {
    let mut buffer = Vec::new();
    let mut chunk = [0_u8; 8192];
    loop {
        match pipe.read(&mut chunk) {
            Ok(0) => break,
            Ok(read) => {
                if buffer.len() + read > limit {
                    return Err(format!("output exceeded the {limit}-byte limit"));
                }
                buffer.extend_from_slice(&chunk[..read]);
            }
            Err(error) => return Err(error.to_string()),
        }
    }
    Ok(buffer)
}

/// Takes a reader thread's result with a deadline: the process has exited,
/// so a pipe still open after this is held by a grandchild, not by data we
/// are still owed.
fn collect_output(
    rx: Option<std::sync::mpsc::Receiver<Result<Vec<u8>, String>>>,
) -> Result<Vec<u8>, String> {
    match rx {
        None => Ok(Vec::new()),
        Some(rx) => match rx.recv_timeout(OUTPUT_DRAIN_DEADLINE) {
            Ok(result) => result,
            Err(_) => Err("timed out draining the process output".to_owned()),
        },
    }
}

pub fn run_ffprobe(args: &[String]) -> Result<String, String> {
    let out = run_process_timeout(&ffprobe_path(), args, PROBE_TIMEOUT)?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(format!("ffprobe: {}", err.trim()));
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

// ---------------------------------------------------------------------------
// Cancellation
// ---------------------------------------------------------------------------

#[derive(Clone, Default)]
pub struct CancellationToken {
    cancelled: Arc<AtomicBool>,
    pid: Arc<Mutex<Option<u32>>>,
}

impl CancellationToken {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        let pid = *self.pid.lock().unwrap();
        if let Some(pid) = pid {
            kill_pid(pid);
        }
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    fn set_pid(&self, pid: u32) {
        *self.pid.lock().unwrap() = Some(pid);
    }

    fn clear_pid(&self) {
        *self.pid.lock().unwrap() = None;
    }
}

fn kill_pid(pid: u32) {
    #[cfg(windows)]
    {
        let mut cmd = Command::new("taskkill");
        cmd.args(["/PID", &pid.to_string(), "/T", "/F"]);
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
        let _ = cmd.output();
    }
    #[cfg(not(windows))]
    {
        let _ = Command::new("kill").args(["-9", &pid.to_string()]).output();
    }
}

#[derive(Clone, Debug)]
pub struct ProgressUpdate {
    pub stage: String,
    pub percent: f64,
    pub speed: String,
    pub fps: f64,
    pub eta_s: f64,
    pub elapsed_s: f64,
}

// ---------------------------------------------------------------------------
// Encoder detection
// ---------------------------------------------------------------------------

fn support_cache() -> &'static Mutex<HashMap<String, Result<(), String>>> {
    static CACHE: OnceLock<Mutex<HashMap<String, Result<(), String>>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn nvenc_cache() -> &'static Mutex<HashMap<String, Vec<String>>> {
    static CACHE: OnceLock<Mutex<HashMap<String, Vec<String>>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn is_vaapi_encoder(encoder_name: &str) -> bool {
    encoder_name.to_ascii_lowercase().ends_with("_vaapi")
}

/// First sorted `/dev/dri/renderD*` node on Linux/Unix.
pub fn vaapi_device() -> Option<String> {
    #[cfg(unix)]
    {
        let mut nodes: Vec<String> = std::fs::read_dir("/dev/dri")
            .ok()?
            .filter_map(|entry| entry.ok())
            .filter_map(|entry| {
                let name = entry.file_name().into_string().ok()?;
                if name.starts_with("renderD") {
                    Some(format!("/dev/dri/{name}"))
                } else {
                    None
                }
            })
            .collect();
        nodes.sort();
        nodes.into_iter().next()
    }
    #[cfg(not(unix))]
    {
        None
    }
}

/// Verifies an encoder by actually encoding a single 256x256 frame, in the
/// same 8-bit 4:2:0 format every export asks for: NVENC refuses anything
/// else ("YUV444P not supported", "No capable devices found"), so probing
/// without `-pix_fmt` can veto a GPU that encodes fine.
///
/// A failure carries the encoder's own last words rather than a bare "no".
pub fn probe_encoder(encoder_name: &str) -> Result<(), String> {
    if let Some(value) = support_cache().lock().unwrap().get(encoder_name) {
        return value.clone();
    }

    let args: Vec<String> = if is_vaapi_encoder(encoder_name) {
        let Some(device) = vaapi_device() else {
            let result = Err("no /dev/dri/renderD* device found".to_string());
            support_cache()
                .lock()
                .unwrap()
                .insert(encoder_name.to_string(), result.clone());
            return result;
        };
        [
            "-y",
            "-hide_banner",
            "-vaapi_device",
            device.as_str(),
            "-f",
            "lavfi",
            "-i",
            "color=c=black:s=256x256:d=0.04",
            "-vf",
            "format=nv12,hwupload",
            "-c:v",
            encoder_name,
            "-f",
            "null",
            "-",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect()
    } else {
        [
            "-y",
            "-hide_banner",
            "-f",
            "lavfi",
            "-i",
            "color=c=black:s=256x256:d=0.04",
            "-pix_fmt",
            "yuv420p",
            "-c:v",
            encoder_name,
            "-f",
            "null",
            "-",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect()
    };

    let result = match run_process_timeout_capped(
        &ffmpeg_path(),
        &args,
        SUPPORT_PROBE_TIMEOUT,
        SUPPORT_OUTPUT_CAP_BYTES,
    ) {
        Ok(out) if out.status.success() => Ok(()),
        Ok(out) => Err(probe_failure_reason(&String::from_utf8_lossy(&out.stderr))),
        Err(error) => Err(error),
    };

    support_cache()
        .lock()
        .unwrap()
        .insert(encoder_name.to_string(), result.clone());
    result
}

pub fn test_encoder_support(encoder_name: &str) -> bool {
    probe_encoder(encoder_name).is_ok()
}

/// One line of FFmpeg's own stderr for a failed probe: the encoder's
/// complaint ("failed", "not supported", …) beats the generic trailer.
fn probe_failure_reason(stderr: &str) -> String {
    let lines: Vec<&str> = stderr
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    let line = lines
        .iter()
        .rev()
        .find(|line| {
            let lower = line.to_ascii_lowercase();
            lower.contains("failed")
                || lower.contains("not supported")
                || lower.contains("no capable")
        })
        .or_else(|| {
            lines
                .iter()
                .rev()
                .find(|line| line.to_ascii_lowercase().contains("error"))
        })
        .or_else(|| lines.last())
        .copied()
        .unwrap_or("ffmpeg gave no reason");
    // Strip FFmpeg's "[av1_nvenc @ 0x…] " prefix.
    let line = match line.find("] ") {
        Some(index) if line.starts_with('[') => &line[index + 2..],
        _ => line,
    };
    let short: String = line.chars().take(160).collect();
    if short.len() < line.len() {
        format!("{short}…")
    } else {
        short
    }
}

/// Why a hardware encoder was passed over, in one line.
fn encoder_unavailable(encoder: &str) -> String {
    match probe_encoder(encoder) {
        Err(reason) => format!("{encoder}: {reason}"),
        Ok(()) => format!("{encoder} unavailable"),
    }
}

pub fn check_nvenc_support() -> bool {
    test_encoder_support("h264_nvenc")
}
pub fn check_nvenc_hevc_support() -> bool {
    test_encoder_support("hevc_nvenc")
}
pub fn check_nvenc_av1_support() -> bool {
    test_encoder_support("av1_nvenc")
}
pub fn check_amf_support() -> bool {
    test_encoder_support("h264_amf")
}

/// Detects which advanced NVENC quality flags the current driver/GPU supports.
pub fn get_nvenc_quality_options(encoder_name: &str, speed: &str) -> Vec<String> {
    let key = format!("{encoder_name}/{speed}");
    if let Some(opts) = nvenc_cache().lock().unwrap().get(&key) {
        return opts.clone();
    }

    // Richest first: each set is probed with a one-frame encode, so an older
    // driver or ffmpeg build falls through to the next instead of failing the
    // export. Measured on a 1080p60 game clip at 4.6 Mb/s (VMAF against the
    // source): the ultra-quality tune with B-frame references is worth about
    // half a point over the plain set, at the same file size.
    let mut candidates: Vec<Vec<&str>> = Vec::new();
    if speed == "hq" {
        candidates.push(vec![
            "-tune",
            "uhq",
            "-preset",
            "p7",
            "-multipass",
            "fullres",
            "-b_ref_mode",
            "middle",
            "-spatial-aq",
            "1",
            "-temporal-aq",
            "1",
            "-rc-lookahead",
            "32",
        ]);
        candidates.push(vec![
            "-tune",
            "uhq",
            "-multipass",
            "fullres",
            "-b_ref_mode",
            "middle",
            "-spatial-aq",
            "1",
            "-temporal-aq",
            "1",
            "-rc-lookahead",
            "32",
        ]);
    }
    candidates.extend([
        vec![
            "-multipass",
            "fullres",
            "-b_ref_mode",
            "middle",
            "-spatial-aq",
            "1",
            "-temporal-aq",
            "1",
            "-rc-lookahead",
            "32",
        ],
        vec![
            "-multipass",
            "fullres",
            "-spatial-aq",
            "1",
            "-temporal-aq",
            "1",
            "-rc-lookahead",
            "32",
        ],
        vec![
            "-multipass",
            "fullres",
            "-spatial-aq",
            "1",
            "-rc-lookahead",
            "32",
        ],
        vec!["-multipass", "fullres"],
        vec![],
    ]);

    let mut chosen: Vec<String> = Vec::new();
    for cand in candidates {
        let mut args: Vec<String> = [
            "-y",
            "-hide_banner",
            "-f",
            "lavfi",
            "-i",
            "color=c=black:s=256x256:d=0.04",
            "-pix_fmt",
            "yuv420p",
            "-c:v",
            encoder_name,
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        args.extend(cand.iter().map(|s| s.to_string()));
        args.extend(["-f", "null", "-"].iter().map(|s| s.to_string()));

        if let Ok(out) = run_process_timeout_capped(
            &ffmpeg_path(),
            &args,
            SUPPORT_PROBE_TIMEOUT,
            SUPPORT_OUTPUT_CAP_BYTES,
        ) {
            if out.status.success() {
                chosen = cand.iter().map(|s| s.to_string()).collect();
                break;
            }
        }
    }

    nvenc_cache().lock().unwrap().insert(key, chosen.clone());
    chosen
}

#[derive(Clone, Debug)]
pub struct ResolvedEncoder {
    pub encoder_name: String,
    pub codec: VideoCodec,
    pub is_hardware: bool,
    pub is_fallback: bool,
    pub fallback_reason: Option<String>,
}

/// Preset mode used by the Discord export profile. It keeps the public
/// encoding entry point stable while selecting the Discord-specific resolver.
pub const DISCORD_PRESET_MODE: &str = "discord";

/// Resolves Discord's hardware-first codec chain. The requested codec is
/// tried first (NVENC, then AMF), followed by the remaining codecs in
/// AV1 → HEVC → H.264 order. CPU encoders are probed only after every
/// hardware candidate has failed.
fn resolve_discord_encoder_with<F>(codec: VideoCodec, mut supports: F) -> ResolvedEncoder
where
    F: FnMut(&str) -> bool,
{
    // Keep the user's codec as the first choice, then use the Discord
    // priority AV1 -> HEVC -> H.264 for hardware fallbacks. In particular,
    // an unavailable AV1 NVENC/AMF must not make us probe libsvtav1 before
    // trying the hardware HEVC and H.264 encoders.
    let mut order = vec![codec];
    for candidate in [VideoCodec::Av1, VideoCodec::Hevc, VideoCodec::H264] {
        if !order.contains(&candidate) {
            order.push(candidate);
        }
    }

    for candidate in &order {
        for vendor in ["nvenc", "amf"] {
            let name = match (candidate, vendor) {
                (VideoCodec::Av1, "nvenc") => "av1_nvenc",
                (VideoCodec::Av1, "amf") => "av1_amf",
                (VideoCodec::Hevc, "nvenc") => "hevc_nvenc",
                (VideoCodec::Hevc, "amf") => "hevc_amf",
                (VideoCodec::H264, "nvenc") => "h264_nvenc",
                (VideoCodec::H264, "amf") => "h264_amf",
                _ => unreachable!(),
            };
            if supports(name) {
                let switched = candidate != &codec;
                return resolved(
                    name,
                    *candidate,
                    true,
                    switched,
                    switched.then(|| {
                        format!(
                            "Requested {} hardware encoder unavailable — using {} ({name}).",
                            codec.upper(),
                            candidate.upper()
                        )
                    }),
                );
            }
        }
    }

    // CPU encoders are deliberately probed only after every hardware
    // candidate above has failed. Try the requested codec first, then the
    // same AV1 -> HEVC -> H.264 priority, so a missing AV1 CPU encoder does
    // not hide a usable HEVC/H.264 fallback.
    for candidate in &order {
        let name = match candidate {
            VideoCodec::Av1 => "libsvtav1",
            VideoCodec::Hevc => "libx265",
            VideoCodec::H264 => "libx264",
        };
        if supports(name) {
            return resolved(
                name,
                *candidate,
                false,
                true,
                Some(format!(
                    "No hardware NVENC/AMF encoder available for Discord — using CPU ({name})."
                )),
            );
        }
    }
    resolved(
        "libx264",
        VideoCodec::H264,
        false,
        true,
        Some("No hardware NVENC/AMF encoder available for Discord — using CPU H.264.".into()),
    )
}

pub fn resolve_discord_encoder(codec: VideoCodec) -> ResolvedEncoder {
    resolve_discord_encoder_with(codec, test_encoder_support)
}

pub fn resolve_encoder(codec: VideoCodec, speed: &str, prefer_hardware: bool) -> ResolvedEncoder {
    let _ = speed;

    match codec {
        VideoCodec::Av1 => {
            if prefer_hardware && test_encoder_support("av1_nvenc") {
                return resolved("av1_nvenc", codec, true, false, None);
            }
            if prefer_hardware && test_encoder_support("av1_amf") {
                return resolved("av1_amf", codec, true, false, None);
            }
            if cfg!(unix) && prefer_hardware && test_encoder_support("av1_vaapi") {
                return resolved("av1_vaapi", codec, true, false, None);
            }
            if test_encoder_support("libsvtav1") {
                return resolved(
                    "libsvtav1",
                    codec,
                    false,
                    prefer_hardware,
                    prefer_hardware.then(|| {
                        let probed = if cfg!(unix) && vaapi_device().is_some() {
                            "av1_vaapi"
                        } else {
                            "av1_nvenc"
                        };
                        format!(
                            "GPU does not support hardware AV1 encoding ({}) — using CPU (libsvtav1).",
                            encoder_unavailable(probed)
                        )
                    }),
                );
            }
            if prefer_hardware && test_encoder_support("hevc_nvenc") {
                return resolved(
                    "hevc_nvenc",
                    VideoCodec::Hevc,
                    true,
                    true,
                    Some("AV1 encoder unavailable — switched to HEVC NVENC.".into()),
                );
            }
            if cfg!(unix) && prefer_hardware && test_encoder_support("hevc_vaapi") {
                return resolved(
                    "hevc_vaapi",
                    VideoCodec::Hevc,
                    true,
                    true,
                    Some("AV1 encoder unavailable — switched to HEVC VA-API.".into()),
                );
            }
            resolved(
                "libx264",
                VideoCodec::H264,
                false,
                true,
                Some("AV1 encoder unavailable — switched to H.264 CPU.".into()),
            )
        }
        VideoCodec::Hevc => {
            if prefer_hardware && test_encoder_support("hevc_nvenc") {
                return resolved("hevc_nvenc", codec, true, false, None);
            }
            if prefer_hardware && test_encoder_support("hevc_amf") {
                return resolved("hevc_amf", codec, true, false, None);
            }
            if cfg!(unix) && prefer_hardware && test_encoder_support("hevc_vaapi") {
                return resolved("hevc_vaapi", codec, true, false, None);
            }
            if test_encoder_support("libx265") {
                return resolved(
                    "libx265",
                    codec,
                    false,
                    prefer_hardware,
                    prefer_hardware.then(|| {
                        let probed = if cfg!(unix) && vaapi_device().is_some() {
                            "hevc_vaapi"
                        } else {
                            "hevc_nvenc"
                        };
                        format!(
                            "GPU does not support hardware HEVC encoding ({}) — using CPU (libx265).",
                            encoder_unavailable(probed)
                        )
                    }),
                );
            }
            resolved(
                "libx264",
                VideoCodec::H264,
                false,
                true,
                Some("HEVC encoder unavailable — switched to H.264 CPU.".into()),
            )
        }
        VideoCodec::H264 => {
            if prefer_hardware && test_encoder_support("h264_nvenc") {
                return resolved("h264_nvenc", codec, true, false, None);
            }
            if prefer_hardware && test_encoder_support("h264_amf") {
                return resolved("h264_amf", codec, true, false, None);
            }
            if cfg!(unix) && prefer_hardware && test_encoder_support("h264_vaapi") {
                return resolved("h264_vaapi", codec, true, false, None);
            }
            resolved(
                "libx264",
                codec,
                false,
                prefer_hardware,
                prefer_hardware.then(|| {
                    if cfg!(unix) {
                        "No hardware H.264 encoder (NVENC/AMF/VA-API) — using CPU (libx264)."
                            .to_string()
                    } else {
                        "No hardware H.264 encoder (NVENC/AMF) — using CPU (libx264).".to_string()
                    }
                }),
            )
        }
    }
}

fn resolved(
    name: &str,
    codec: VideoCodec,
    hw: bool,
    fallback: bool,
    reason: Option<String>,
) -> ResolvedEncoder {
    ResolvedEncoder {
        encoder_name: name.to_string(),
        codec,
        is_hardware: hw,
        is_fallback: fallback,
        fallback_reason: reason,
    }
}

pub fn parse_preset_mode(preset_mode: &str) -> (VideoCodec, String, bool) {
    let m = preset_mode.trim().to_ascii_lowercase();
    let codec = if m.contains("av1") {
        VideoCodec::Av1
    } else if m.contains("hevc") || m.contains("h265") || m.contains("x265") {
        VideoCodec::Hevc
    } else {
        VideoCodec::H264
    };

    let is_cpu = m.contains("cpu") || m.starts_with("lib") || m.contains("svt");
    let prefer_hw = !is_cpu;

    let speed = if m.contains("fast") || m.contains("veryfast") || m.contains("speed") {
        "fast"
    } else if m.contains("balanced") || m.contains("medium") {
        "balanced"
    } else {
        "hq"
    };

    (codec, speed.to_string(), prefer_hw)
}

// ---------------------------------------------------------------------------
// Argument building
// ---------------------------------------------------------------------------

pub fn container_mux_args(output_path: &str) -> Vec<String> {
    let ext = Path::new(output_path)
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if matches!(ext.as_str(), "mp4" | "m4v" | "mov" | "m4a") {
        vec!["-movflags".into(), "+faststart".into()]
    } else {
        Vec::new()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OutputSizeDecision {
    Accept,
    Retry,
    Fail,
}

fn output_size_decision(
    actual_size: i64,
    hard_limit_bytes: i64,
    attempt: i32,
    max_attempts: i32,
) -> OutputSizeDecision {
    if actual_size <= hard_limit_bytes {
        OutputSizeDecision::Accept
    } else if attempt < max_attempts {
        OutputSizeDecision::Retry
    } else {
        OutputSizeDecision::Fail
    }
}

fn corrected_video_kbps(
    current_vkbps: i32,
    actual_size: i64,
    fixed_overhead: i64,
    hard_limit_bytes: i64,
    attempt: i32,
) -> i32 {
    let measured_video = (actual_size - fixed_overhead).max(1000);
    let safety = if attempt == 1 { 0.99 } else { 0.995 };
    let target_video = ((hard_limit_bytes as f64 * safety) as i64 - fixed_overhead).max(1000);
    let scale = (target_video as f64 / measured_video as f64).min(0.98);
    ((current_vkbps as f64 * scale) as i32).max(25)
}

fn format_target_for_unit(target_mb: f64, unit: SizeUnit) -> String {
    let bytes = plan::get_hard_limit_bytes(target_mb, unit).max(0) as u64;
    plan::format_size_for_unit(bytes, unit)
}

/// Whether a stream copy really covers only the requested range.
///
/// `-c copy` can only start on a keyframe, so a cut that misses one arrives with
/// extra footage in front and less at the end while still reporting the wanted
/// duration. Checking the real span keeps the trim honest: a miss falls back to
/// the frame-accurate re-encode instead of shipping the wrong seconds.
fn trim_is_exact(path: &Path, expected_s: f64, fps: f64) -> bool {
    if expected_s <= 0.0 {
        return false;
    }
    let Ok((start, duration)) = crate::media::content_span(&path.to_string_lossy()) else {
        return false;
    };
    // Two frames of slack, but never more than half a second: a slow slideshow
    // source must not turn a clear miss into a pass.
    let tolerance = (2.0 / fps.max(1.0)).clamp(0.12, 0.5);
    start.abs() <= tolerance && (duration - expected_s).abs() <= tolerance
}

/// Timestamp normalization shared by every AAC/Opus encoding path. It is
/// deliberately channel-layout neutral: mono stays mono and stereo stays
/// stereo; only the mix graph requests an explicit stereo downmix.
const AUDIO_PTS_NORMALIZE: &str = "aresample=async=1:first_pts=0,asetpts=PTS-STARTPTS";

pub fn build_audio_stream_args(has_audio: bool, a_kbps: i32) -> Vec<String> {
    if has_audio && a_kbps > 0 {
        vec![
            "-map".into(),
            "0:v:0".into(),
            "-map".into(),
            "0:a:0?".into(),
            "-c:a".into(),
            "aac".into(),
            "-b:a".into(),
            format!("{a_kbps}k"),
            // Game captures are often 5.1; social platforms (and the size plan,
            // which budgets for stereo) expect a stereo track. Squeezing 5.1 into
            // the stereo bitrate audibly wrecks the sound.
            "-ac".into(),
            "2".into(),
            "-af".into(),
            AUDIO_PTS_NORMALIZE.into(),
        ]
    } else {
        vec!["-map".into(), "0:v:0".into(), "-an".into()]
    }
}

/// Whether any aligned gain is off the recorded level (100%), beyond a
/// whisper of tolerance. Timestamp normalization is independent of this
/// decision and is applied even when every gain is exactly 100%.
fn gains_active(gains: Option<&[f32]>) -> bool {
    gains.is_some_and(|gains| gains.iter().any(|gain| (gain - 100.0).abs() > 0.01))
}

/// The gain for the track at `index`; missing entries keep 100%.
fn gain_at(gains: Option<&[f32]>, index: usize) -> f32 {
    gains
        .and_then(|gains| gains.get(index))
        .copied()
        .unwrap_or(100.0)
}

/// `volume` filter operand for a percent gain: 50% → "0.5", 150% → "1.5".
fn gain_literal(percent: f32) -> String {
    let text = format!("{:.4}", (percent.max(0.0) / 100.0) as f64);
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text.is_empty() {
        "0".to_owned()
    } else {
        text.to_owned()
    }
}

/// Channel counts in output-stream order for a selected set of inputs.
/// Missing metadata keeps the legacy behaviour instead of guessing a layout.
fn selected_audio_channels(video_info: &VideoInfo, selected: &[u32]) -> Vec<u32> {
    selected
        .iter()
        .map(|ordinal| {
            video_info
                .audio_streams
                .iter()
                .find(|stream| stream.ordinal == *ordinal)
                .map(|stream| stream.channels)
                .or_else(|| (*ordinal == 0).then_some(video_info.audio_channels))
                .unwrap_or(0)
        })
        .collect()
}

/// AAC/MP4 does not benefit from an arbitrary 7.1 recorder stream. Downmix
/// only inputs that actually have more than two channels; mono and stereo
/// selections keep their existing layout. A global `-ac 2` (the single-track
/// and mixed paths) already covers every output and needs no per-stream option.
fn downmix_multichannel_outputs(args: &mut Vec<String>, channels: &[u32]) {
    if args
        .windows(2)
        .any(|pair| pair[0] == "-ac" && pair[1] == "2")
    {
        return;
    }
    for (index, count) in channels.iter().enumerate() {
        if *count > 2 {
            args.extend([format!("-ac:a:{index}"), "2".into()]);
        }
    }
}

/// `[0:a:N]<PTS normalization>,volume=<gain>[agN]` segments for every
/// selected track, joined by `;`. Every track gets a segment (100% →
/// `volume=1`) so the graph is uniform whenever any gain is off 100 — a
/// level change can never stream-copy, the audio always passes through the
/// filter.
fn audio_gain_chain(selected: &[u32], gains: Option<&[f32]>) -> String {
    selected
        .iter()
        .enumerate()
        .map(|(index, ordinal)| {
            format!(
                "[0:a:{ordinal}]{AUDIO_PTS_NORMALIZE},volume={}[ag{index}]",
                gain_literal(gain_at(gains, index))
            )
        })
        .collect::<Vec<_>>()
        .join(";")
}

/// Audio mapping for exports from multi-track sources (recorder clips carry
/// one track per application plus the microphone), keeping the tracks
/// separate. `build_audio_stream_args_for_mode` is the mode-aware entry
/// point; this stays the separate-track (and historical) mapping.
///
/// `selected` holds audio stream ordinals (`0:a:N`). A single first track
/// keeps the legacy stereo mapping, with timestamp normalization before AAC;
/// with several tracks each track keeps its own layout (a mono microphone
/// stays mono) and receives the full per-track bitrate. An empty selection
/// exports silently.
pub fn build_audio_stream_args_selected(
    selected: &[u32],
    total_kbps: i32,
    gains: Option<&[f32]>,
) -> Vec<String> {
    if selected.is_empty() || total_kbps <= 0 {
        return vec!["-map".into(), "0:v:0".into(), "-an".into()];
    }
    if selected == [0] {
        let mut args = build_audio_stream_args(true, total_kbps);
        if gains_active(gains) {
            let filter = format!(
                "{AUDIO_PTS_NORMALIZE},volume={}",
                gain_literal(gain_at(gains, 0))
            );
            // build_audio_stream_args already supplies the timestamp filter;
            // replace it rather than adding a second -af option.
            if let Some(index) = args.iter().position(|arg| arg == "-af") {
                args[index + 1] = filter;
            } else {
                args.extend(["-af".into(), filter]);
            }
        }
        return args;
    }
    let mut args = vec!["-map".to_string(), "0:v:0".to_string()];
    if gains_active(gains) {
        args.extend(["-filter_complex".into(), audio_gain_chain(selected, gains)]);
        for index in 0..selected.len() {
            args.push("-map".into());
            args.push(format!("[ag{index}]"));
        }
    } else {
        for ordinal in selected {
            args.push("-map".into());
            args.push(format!("0:a:{ordinal}"));
        }
    }
    let per_stream = total_kbps;
    args.extend([
        "-c:a".to_string(),
        "aac".to_string(),
        "-b:a".to_string(),
        format!("{per_stream}k"),
    ]);
    if !gains_active(gains) {
        // With no per-input graph, -af applies the same normalization to
        // every selected output stream. Gain graphs normalize each input
        // inside audio_gain_chain instead.
        args.extend(["-af".into(), AUDIO_PTS_NORMALIZE.into()]);
    }
    args
}

/// Normalize each recorder input before it reaches `amix`. Recorder clips can
/// contain negative AAC priming timestamps, multichannel process-loopback
/// streams and gaps between capture sessions. Starting every input at PTS 0
/// and converting it to stereo keeps those timeline irregularities away from
/// the mixer and the AAC/MP4 muxer.
const AUDIO_MIX_INPUT_NORMALIZE: &str =
    "aresample=async=1:first_pts=0,asetpts=PTS-STARTPTS,aformat=sample_fmts=fltp:channel_layouts=stereo";

/// One normalized input for the mix graph. Gains are applied after the
/// timeline/layout conversion so a gain change cannot reintroduce bad PTS.
fn audio_mix_input_chain(selected: &[u32], gains: Option<&[f32]>) -> String {
    selected
        .iter()
        .enumerate()
        .map(|(index, ordinal)| {
            format!(
                "[0:a:{ordinal}]{AUDIO_MIX_INPUT_NORMALIZE},volume={}[am{index}]",
                gain_literal(gain_at(gains, index))
            )
        })
        .collect::<Vec<_>>()
        .join(";")
}

/// Filter graph summing `selected` (`0:a:N`) tracks into `[aout]`.
/// Every input is normalized and downmixed before `amix`; `normalize=0`
/// preserves the user's balance and the limiter prevents clipping.
///
/// `apad` must have a finite target. Plain `apad` is an infinite source: when
/// a caller uses input `-to` without an output `-t`, `atrim` can be starved by
/// the resulting timestamp overflow and FFmpeg writes audio until it runs out
/// of memory. `whole_dur` makes the padding self-limiting, while the output
/// `-t` added by the callers is a second, independent bound.
fn audio_mix_filter(selected: &[u32], gains: Option<&[f32]>, dur_s: f64) -> String {
    let inputs = audio_mix_input_chain(selected, gains);
    let labels: String = selected
        .iter()
        .enumerate()
        .map(|(index, _)| format!("[am{index}]"))
        .collect();
    let pad_trim = format!(",apad=whole_dur={dur_s:.3},atrim=duration={dur_s:.3}");
    format!(
        "{inputs};{labels}amix=inputs={}:duration=longest:dropout_transition=0:normalize=0,alimiter=limit=0.99:level=0{pad_trim}[aout]",
        selected.len()
    )
}

/// Mode-aware audio mapping for a video export. `Separate` (and a single
/// selected track in either mode) delegates to
/// `build_audio_stream_args_selected`; `Mix` with several tracks sums them
/// into one stereo AAC stream at the full `total_kbps` budget, so the
/// result plays in Discord and browsers that only play the first track.
/// An empty selection exports silently.
pub fn build_audio_stream_args_for_mode(
    selected: &[u32],
    total_kbps: i32,
    mode: AudioTrackMode,
    gains: Option<&[f32]>,
    dur_s: f64,
) -> Vec<String> {
    if selected.is_empty() || total_kbps <= 0 {
        return vec!["-map".into(), "0:v:0".into(), "-an".into()];
    }
    if mode == AudioTrackMode::Separate || selected.len() == 1 {
        return build_audio_stream_args_selected(selected, total_kbps, gains);
    }
    vec![
        "-map".into(),
        "0:v:0".into(),
        "-filter_complex".into(),
        audio_mix_filter(selected, gains, dur_s),
        "-map".into(),
        "[aout]".into(),
        "-c:a".into(),
        "aac".into(),
        "-b:a".into(),
        format!("{total_kbps}k"),
        "-ac".into(),
        "2".into(),
    ]
}

/// Whether this ffmpeg build carries a filter, checked once per process.
///
/// Tonemapping needs `zscale` (libzimg), which not every build ships; asking
/// first means an HDR clip exports with a working chain or reports that it
/// could not be mapped, instead of failing in the middle of an encode.
pub fn supports_filter(name: &str) -> bool {
    static CACHE: OnceLock<Mutex<HashMap<String, bool>>> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    if let Some(known) = cache.lock().unwrap().get(name) {
        return *known;
    }
    let available = run_process_timeout_capped(
        &ffmpeg_path(),
        &[
            "-hide_banner".to_string(),
            "-loglevel".to_string(),
            "error".to_string(),
            "-h".to_string(),
            format!("filter={name}"),
        ],
        SUPPORT_PROBE_TIMEOUT,
        SUPPORT_OUTPUT_CAP_BYTES,
    )
    .map(|out| {
        let text = String::from_utf8_lossy(&out.stdout);
        text.contains(&format!("Filter {name}"))
    })
    .unwrap_or(false);
    cache.lock().unwrap().insert(name.to_string(), available);
    available
}

/// Escape a path for x265's `:-separated` parameter parser. x265-params
/// receives one FFmpeg argument, so a Windows drive colon must be escaped;
/// forward slashes keep the remaining path unambiguous.
fn x265_stats_path(stats_file: &str) -> String {
    stats_file.replace('\\', "/").replace(':', "\\:")
}

pub fn build_encoder_video_args(
    encoder_name: &str,
    v_kbps: i32,
    speed: &str,
    pass_num: u8,
    stats_file: &str,
) -> Vec<String> {
    let enc = encoder_name.to_ascii_lowercase();
    let s = |v: &str| v.to_string();

    if enc.contains("nvenc") {
        let preset = if speed == "hq" {
            "p6"
        } else if speed == "fast" {
            "p3"
        } else {
            "p4"
        };
        // NVENC `-tune` only accepts hq/ll/ull/lossless (plus uhq on
        // HEVC/AV1); `fast` and `medium` are x264 preset names and make
        // FFmpeg abort with "Error setting option tune to value fast".
        // NVENC speed comes from `-preset` p1-p7 above instead, so the
        // fast speed omits `-tune` entirely (FFmpeg's default tune is hq)
        // and every other speed asks for the valid hq tune explicitly.
        // The probed ultra-quality set appended below may still add its
        // own `-tune uhq` on builds that support it.
        let maxrate = (v_kbps as f64 * 1.5) as i32;
        let bufsize = (v_kbps as f64 * 2.0) as i32;
        let mut args: Vec<String> = vec![s("-c:v"), s(encoder_name), s("-preset"), s(preset)];
        if speed != "fast" {
            args.extend([s("-tune"), s("hq")]);
        }
        args.extend([
            s("-rc:v"),
            s("vbr"),
            s("-b:v"),
            format!("{v_kbps}k"),
            s("-maxrate"),
            format!("{maxrate}k"),
            s("-bufsize"),
            format!("{bufsize}k"),
        ]);
        args.extend(get_nvenc_quality_options(encoder_name, speed));
        args.extend([s("-pix_fmt"), s("yuv420p")]);
        return args;
    }

    if enc.contains("amf") {
        let quality = if speed == "hq" { "quality" } else { "speed" };
        let maxrate = (v_kbps as f64 * 1.5) as i32;
        let bufsize = (v_kbps as f64 * 2.0) as i32;
        return vec![
            s("-c:v"),
            s(encoder_name),
            s("-usage"),
            s("transcoding"),
            s("-quality"),
            s(quality),
            s("-rc"),
            s("vbr_peak"),
            s("-b:v"),
            format!("{v_kbps}k"),
            s("-maxrate"),
            format!("{maxrate}k"),
            s("-bufsize"),
            format!("{bufsize}k"),
            s("-pix_fmt"),
            s("yuv420p"),
        ];
    }

    if enc.contains("vaapi") {
        let maxrate = (v_kbps as f64 * 1.5) as i32;
        let bufsize = (v_kbps as f64 * 2.0) as i32;
        // Frames are uploaded to VA-API surfaces via `format=nv12,hwupload`,
        // so `-pix_fmt yuv420p` must not be forced here.
        return vec![
            s("-c:v"),
            s(encoder_name),
            s("-rc_mode"),
            s("VBR"),
            s("-b:v"),
            format!("{v_kbps}k"),
            s("-maxrate"),
            format!("{maxrate}k"),
            s("-bufsize"),
            format!("{bufsize}k"),
        ];
    }

    if enc.contains("x264") {
        let cpu_preset = if speed == "hq" {
            "slow"
        } else if speed == "fast" {
            "veryfast"
        } else {
            "medium"
        };
        let maxrate = (v_kbps as f64 * 1.35) as i32;
        let bufsize = (v_kbps as f64 * 2.0) as i32;

        if pass_num == 1 {
            return vec![
                s("-c:v"),
                s("libx264"),
                s("-b:v"),
                format!("{v_kbps}k"),
                s("-preset"),
                s(cpu_preset),
                s("-pass"),
                s("1"),
                s("-passlogfile"),
                s(stats_file),
                s("-pix_fmt"),
                s("yuv420p"),
            ];
        }
        if pass_num == 2 {
            return vec![
                s("-c:v"),
                s("libx264"),
                s("-b:v"),
                format!("{v_kbps}k"),
                s("-maxrate"),
                format!("{maxrate}k"),
                s("-bufsize"),
                format!("{bufsize}k"),
                s("-preset"),
                s(cpu_preset),
                s("-pass"),
                s("2"),
                s("-passlogfile"),
                s(stats_file),
                s("-pix_fmt"),
                s("yuv420p"),
            ];
        }
        return vec![
            s("-c:v"),
            s("libx264"),
            s("-b:v"),
            format!("{v_kbps}k"),
            s("-maxrate"),
            format!("{maxrate}k"),
            s("-bufsize"),
            format!("{bufsize}k"),
            s("-preset"),
            s(cpu_preset),
            s("-pix_fmt"),
            s("yuv420p"),
        ];
    }

    if enc.contains("x265") {
        let cpu_preset = if speed == "hq" {
            "slow"
        } else if speed == "fast" {
            "fast"
        } else {
            "medium"
        };
        let stats_opt = x265_stats_path(stats_file);
        let maxrate = (v_kbps as f64 * 1.35) as i32;
        let bufsize = (v_kbps as f64 * 2.0) as i32;

        if pass_num == 1 {
            return vec![
                s("-c:v"),
                s("libx265"),
                s("-b:v"),
                format!("{v_kbps}k"),
                s("-preset"),
                s(cpu_preset),
                s("-x265-params"),
                format!("pass=1:stats={stats_opt}"),
                s("-pix_fmt"),
                s("yuv420p"),
            ];
        }
        if pass_num == 2 {
            return vec![
                s("-c:v"),
                s("libx265"),
                s("-b:v"),
                format!("{v_kbps}k"),
                s("-preset"),
                s(cpu_preset),
                s("-x265-params"),
                format!("pass=2:stats={stats_opt}:vbv-maxrate={maxrate}:vbv-bufsize={bufsize}"),
                s("-pix_fmt"),
                s("yuv420p"),
            ];
        }
        return vec![
            s("-c:v"),
            s("libx265"),
            s("-b:v"),
            format!("{v_kbps}k"),
            s("-preset"),
            s(cpu_preset),
            s("-x265-params"),
            format!("vbv-maxrate={maxrate}:vbv-bufsize={bufsize}"),
            s("-pix_fmt"),
            s("yuv420p"),
        ];
    }

    if enc.contains("svt") || enc.contains("av1") {
        let svt_preset = if speed == "hq" {
            "5"
        } else if speed == "fast" {
            "8"
        } else {
            "6"
        };
        if pass_num == 1 {
            return vec![
                s("-c:v"),
                s("libsvtav1"),
                s("-b:v"),
                format!("{v_kbps}k"),
                s("-preset"),
                s(svt_preset),
                s("-pass"),
                s("1"),
                s("-passlogfile"),
                s(stats_file),
                s("-pix_fmt"),
                s("yuv420p"),
            ];
        }
        if pass_num == 2 {
            return vec![
                s("-c:v"),
                s("libsvtav1"),
                s("-b:v"),
                format!("{v_kbps}k"),
                s("-preset"),
                s(svt_preset),
                s("-pass"),
                s("2"),
                s("-passlogfile"),
                s(stats_file),
                s("-pix_fmt"),
                s("yuv420p"),
            ];
        }
        return vec![
            s("-c:v"),
            s("libsvtav1"),
            s("-b:v"),
            format!("{v_kbps}k"),
            s("-preset"),
            s(svt_preset),
            s("-pix_fmt"),
            s("yuv420p"),
        ];
    }

    vec![
        s("-c:v"),
        s("libx264"),
        s("-b:v"),
        format!("{v_kbps}k"),
        s("-preset"),
        s("medium"),
        s("-pix_fmt"),
        s("yuv420p"),
    ]
}

// ---------------------------------------------------------------------------
// Progress runner
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
/// Owns a running child process and guarantees it is killed *and* reaped if the
/// function unwinds or returns early. Without it, every `?` between `spawn()` and
/// `wait()` leaked a running FFmpeg that kept writing the temp file.
struct ChildGuard {
    child: Option<Child>,
}

impl ChildGuard {
    fn new(child: Child) -> Self {
        Self { child: Some(child) }
    }

    fn child_mut(&mut self) -> &mut Child {
        self.child.as_mut().expect("child already reaped")
    }

    /// Hands the child over to the caller, which then has to reap it itself.
    fn take(&mut self) -> Option<Child> {
        self.child.take()
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// Seek/trim arguments shared by every video encode attempt.
///
/// `-ss` is an *input* option: FFmpeg jumps to the nearest keyframe before
/// `start_s` and decodes only the clip, instead of decoding the whole file up to
/// `start_s` on every pass. Because the output timeline starts at zero when the
/// seek happens on the input, the length is expressed with `-t` rather than the
/// absolute `-to`. Seeking accuracy is unaffected (verified frame-by-frame on a
/// timecoded source). Audio filters pad and trim to the same `dur_s`; `-t`
/// is an upper bound, not a substitute for padding a shorter audio stream.
fn video_trim_args(input_path: &str, start_s: f64, dur_s: f64) -> Vec<String> {
    vec![
        "-ss".into(),
        format!("{start_s:.6}"),
        "-i".into(),
        input_path.to_string(),
        "-t".into(),
        format!("{dur_s:.6}"),
    ]
}

#[allow(clippy::too_many_arguments)]
fn run_ffmpeg_progress(
    args: Vec<String>,
    total_duration_s: f64,
    stage: &str,
    progress: &mut dyn FnMut(&ProgressUpdate),
    cancel: &CancellationToken,
    stage_weight: f64,
    stage_offset: f64,
) -> Result<(), String> {
    let mut cmd = command(&ffmpeg_path());
    cmd.args(&args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let child = cmd
        .spawn()
        .map_err(|e| format!("{}: {e}", i18n::t("err_run_ffmpeg")))?;
    let mut guard = ChildGuard::new(child);
    let pid = guard.child_mut().id();
    cancel.set_pid(pid);

    let stderr = guard
        .child_mut()
        .stderr
        .take()
        .ok_or_else(|| i18n::t("err_no_stderr").to_string())?;
    let tail = Arc::new(Mutex::new(VecDeque::<String>::new()));
    let tail_thread = tail.clone();
    let stderr_thread = std::thread::spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            let mut guard = tail_thread.lock().unwrap();
            if guard.len() >= 80 {
                guard.pop_front();
            }
            guard.push_back(line);
        }
    });

    let stdout = guard
        .child_mut()
        .stdout
        .take()
        .ok_or_else(|| i18n::t("err_no_stdout").to_string())?;
    let started = Instant::now();
    let mut out_time_us: i64 = 0;
    let mut speed_str = "1.0x".to_string();
    let mut fps_val = 0.0f64;
    let mut was_cancelled = false;

    for line in BufReader::new(stdout).lines().map_while(Result::ok) {
        if cancel.is_cancelled() {
            was_cancelled = true;
            // Kill through the handle instead of `taskkill /PID`: the PID may
            // already belong to an unrelated process by now.
            let _ = guard.child_mut().kill();
            break;
        }
        let Some((key, value)) = line.trim().split_once('=') else {
            continue;
        };
        match key {
            "out_time_us" | "out_time_ms" => {
                if let Ok(us) = value.parse::<i64>() {
                    out_time_us = us;
                }
            }
            "speed" => speed_str = value.to_string(),
            "fps" => {
                if let Ok(fps) = value.parse::<f64>() {
                    fps_val = fps;
                }
            }
            _ => {}
        }

        let current_s = out_time_us as f64 / 1_000_000.0;
        let sub = (current_s / total_duration_s.max(0.1)).clamp(0.0, 1.0);
        let overall = stage_offset + sub * stage_weight * 100.0;
        let speed_factor = speed_str
            .trim_end_matches('x')
            .parse::<f64>()
            .unwrap_or(1.0)
            .max(0.01);
        let eta = ((total_duration_s - current_s).max(0.0)) / speed_factor;

        progress(&ProgressUpdate {
            stage: stage.to_string(),
            percent: overall,
            speed: speed_str.clone(),
            fps: fps_val,
            eta_s: eta,
            elapsed_s: started.elapsed().as_secs_f64(),
        });
    }

    let status = match guard.take() {
        Some(mut child) => child
            .wait()
            .map_err(|e| format!("{}: {e}", i18n::t("err_wait_ffmpeg")))?,
        None => return Err(i18n::t("err_cancelled").to_string()),
    };
    cancel.clear_pid();
    let _ = stderr_thread.join();

    if was_cancelled || cancel.is_cancelled() {
        return Err(i18n::t("err_cancelled").to_string());
    }

    if !status.success() {
        let stderr_text = tail
            .lock()
            .unwrap()
            .iter()
            .cloned()
            .collect::<Vec<_>>()
            .join("\n");
        let snippet = tail_chars(stderr_text.trim(), 1800);
        return Err(format!("{}\n{snippet}", i18n::t("err_ffmpeg")));
    }

    progress(&ProgressUpdate {
        stage: stage.to_string(),
        percent: stage_offset + stage_weight * 100.0,
        speed: speed_str,
        fps: fps_val,
        eta_s: 0.0,
        elapsed_s: started.elapsed().as_secs_f64(),
    });
    Ok(())
}

/// Returns at most the last `max_chars` characters of `text`.
///
/// Slicing by byte length panics when the cut lands inside a multi-byte UTF-8
/// sequence, which happens routinely with non-ASCII paths echoed by FFmpeg
/// (e.g. `C:\\Users\\użytkownik\\...`), so the trim is done on character boundaries.
fn tail_chars(text: &str, max_chars: usize) -> &str {
    if max_chars == 0 {
        return &text[text.len()..];
    }
    let mut chars = 0;
    for (index, _) in text.char_indices().rev() {
        chars += 1;
        if chars == max_chars {
            return &text[index..];
        }
    }
    text
}

// ---------------------------------------------------------------------------
// File helpers
// ---------------------------------------------------------------------------

fn same_file(a: &str, b: &str) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(pa), Ok(pb)) => pa == pb,
        _ => {
            let na = std::path::absolute(a)
                .map(|p| p.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_else(|_| a.to_ascii_lowercase());
            let nb = std::path::absolute(b)
                .map(|p| p.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_else(|_| b.to_ascii_lowercase());
            na == nb
        }
    }
}

#[cfg(windows)]
fn replace_file(src: &Path, dst: &Path) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    extern "system" {
        fn MoveFileExW(existing: *const u16, new_name: *const u16, flags: u32) -> i32;
    }
    const MOVEFILE_REPLACE_EXISTING: u32 = 0x1;

    let src_w: Vec<u16> = src.as_os_str().encode_wide().chain(Some(0)).collect();
    let dst_w: Vec<u16> = dst.as_os_str().encode_wide().chain(Some(0)).collect();
    let ok = unsafe { MoveFileExW(src_w.as_ptr(), dst_w.as_ptr(), MOVEFILE_REPLACE_EXISTING) };
    if ok == 0 {
        Err(format!(
            "{}: {}",
            i18n::t("err_replace_output"),
            std::io::Error::last_os_error()
        ))
    } else {
        Ok(())
    }
}

#[cfg(not(windows))]
fn replace_file(src: &Path, dst: &Path) -> Result<(), String> {
    if dst.exists() {
        std::fs::remove_file(dst).map_err(|e| e.to_string())?;
    }
    std::fs::rename(src, dst).map_err(|e| e.to_string())
}

/// Gives `target` the modification time of `source`.
///
/// A trimmed export is a brand new file, but it is the same *recording*: keeping
/// the source timestamp means the gallery, the date sorter and Windows Explorer
/// all still show when the clip was captured instead of when it was cut.
fn copy_modified_time(source: &Path, target: &Path) {
    let Ok(modified) = std::fs::metadata(source).and_then(|meta| meta.modified()) else {
        return;
    };
    if let Ok(file) = std::fs::OpenOptions::new().write(true).open(target) {
        let _ = file.set_modified(modified);
    }
}

fn temp_tag() -> String {
    // Two jobs started in the same millisecond from the same process (parallel
    // queue) would otherwise share temp files and overwrite each other.
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let sequence = SEQUENCE.fetch_add(1, Ordering::Relaxed);
    format!("{}_{}_{}", millis, std::process::id(), sequence)
}

// ---------------------------------------------------------------------------
// Video encoding
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
pub fn encode_video(
    input_path: &str,
    output_path: &str,
    start_s: f64,
    end_s: f64,
    target_mb: f64,
    preset_mode: &str,
    codec: Option<VideoCodec>,
    speed: &str,
    prefer_hardware: Option<bool>,
    crop_box: Option<&CropBox>,
    progress: &mut dyn FnMut(&ProgressUpdate),
    cancel: &CancellationToken,
) -> Result<PathBuf, String> {
    encode_video_with_game(
        input_path,
        output_path,
        start_s,
        end_s,
        target_mb,
        preset_mode,
        codec,
        speed,
        prefer_hardware,
        crop_box,
        None,
        None,
        None,
        progress,
        cancel,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn encode_video_with_game(
    input_path: &str,
    output_path: &str,
    start_s: f64,
    end_s: f64,
    target_mb: f64,
    preset_mode: &str,
    codec: Option<VideoCodec>,
    speed: &str,
    prefer_hardware: Option<bool>,
    crop_box: Option<&CropBox>,
    game: Option<&str>,
    include_audio: Option<&[u32]>,
    include_audio_gains: Option<&[f32]>,
    progress: &mut dyn FnMut(&ProgressUpdate),
    cancel: &CancellationToken,
) -> Result<PathBuf, String> {
    encode_video_with_game_mode(
        input_path,
        output_path,
        start_s,
        end_s,
        target_mb,
        SizeUnit::Megabyte,
        preset_mode,
        codec,
        speed,
        prefer_hardware,
        crop_box,
        game,
        include_audio,
        include_audio_gains,
        AudioTrackMode::Separate,
        progress,
        cancel,
    )
}

/// Encodes with the normal resolver. Kept as the stable public entry point;
/// callers that already have a plan can use
/// [`encode_video_with_game_mode_and_encoder`] to reuse its exact choice.
#[allow(clippy::too_many_arguments)]
pub fn encode_video_with_game_mode(
    input_path: &str,
    output_path: &str,
    start_s: f64,
    end_s: f64,
    target_mb: f64,
    unit: SizeUnit,
    preset_mode: &str,
    codec: Option<VideoCodec>,
    speed: &str,
    prefer_hardware: Option<bool>,
    crop_box: Option<&CropBox>,
    game: Option<&str>,
    include_audio: Option<&[u32]>,
    include_audio_gains: Option<&[f32]>,
    audio_mode: AudioTrackMode,
    progress: &mut dyn FnMut(&ProgressUpdate),
    cancel: &CancellationToken,
) -> Result<PathBuf, String> {
    encode_video_with_game_mode_and_encoder(
        input_path,
        output_path,
        start_s,
        end_s,
        target_mb,
        unit,
        preset_mode,
        codec,
        speed,
        prefer_hardware,
        crop_box,
        game,
        include_audio,
        include_audio_gains,
        audio_mode,
        None,
        progress,
        cancel,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn encode_video_with_game_mode_and_encoder(
    input_path: &str,
    output_path: &str,
    start_s: f64,
    end_s: f64,
    target_mb: f64,
    unit: SizeUnit,
    preset_mode: &str,
    codec: Option<VideoCodec>,
    speed: &str,
    prefer_hardware: Option<bool>,
    crop_box: Option<&CropBox>,
    game: Option<&str>,
    include_audio: Option<&[u32]>,
    include_audio_gains: Option<&[f32]>,
    audio_mode: AudioTrackMode,
    resolved_encoder: Option<&ResolvedEncoder>,
    progress: &mut dyn FnMut(&ProgressUpdate),
    cancel: &CancellationToken,
) -> Result<PathBuf, String> {
    if !Path::new(input_path).exists() {
        return Err(format!("{}: {input_path}", i18n::t("err_input_not_found")));
    }
    if end_s <= start_s {
        return Err(i18n::t("err_end_before_start").to_string());
    }
    if same_file(input_path, output_path) {
        return Err(i18n::t("err_output_is_source").to_string());
    }

    let out_dir = Path::new(output_path)
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| PathBuf::from("."));
    std::fs::create_dir_all(&out_dir).map_err(|e| e.to_string())?;

    let video_info = crate::media::probe_video_strict(input_path)?;

    let mut actual_codec_choice = codec;
    let mut speed_choice = speed.to_string();
    let mut prefer_hw = prefer_hardware.unwrap_or(true);

    if actual_codec_choice.is_none() {
        let (parsed_codec, parsed_speed, parsed_hw) = parse_preset_mode(preset_mode);
        actual_codec_choice = Some(parsed_codec);
        if speed.is_empty() || speed == "hq" {
            speed_choice = parsed_speed;
        }
        if prefer_hardware.is_none() {
            prefer_hw = parsed_hw;
        }
    } else if prefer_hardware.is_none() {
        let lower = preset_mode.to_ascii_lowercase();
        prefer_hw = !(lower.contains("cpu") || lower.starts_with("lib"));
    }

    let codec_choice = actual_codec_choice.unwrap_or(VideoCodec::H264);
    let resolved = if let Some(resolved) = resolved_encoder {
        // Reuse the plan's exact choice when the caller already calculated it.
        resolved.clone()
    } else if preset_mode.eq_ignore_ascii_case(DISCORD_PRESET_MODE) {
        resolve_discord_encoder(codec_choice)
    } else {
        resolve_encoder(codec_choice, &speed_choice, prefer_hw)
    };
    let encoder_name = resolved.encoder_name.clone();
    let actual_codec = resolved.codec;

    let mut plan: Plan = plan::calculate_plan_with_audio_and_encoder(
        &video_info,
        start_s,
        end_s,
        target_mb,
        unit,
        input_path,
        i18n::lang_code(),
        crop_box,
        include_audio,
        audio_mode,
        &resolved,
    )?;
    plan.include_audio_gains = include_audio_gains.map(|gains| gains.to_vec());

    let dur_s = plan.duration_s;
    let audio_bytes = plan.audio_bytes;
    let overhead_bytes = plan.overhead_bytes;
    let has_audio = plan.has_audio;
    let hard_limit_bytes = plan.hard_limit_bytes;
    let filter_str = plan.filter_str.clone();
    let a_kbps = plan.audio_kbps;

    let ffmpeg = ffmpeg_path();
    let tag = temp_tag();
    let file_name = Path::new(output_path)
        .file_name()
        .map(|f| f.to_string_lossy().to_string())
        .unwrap_or_else(|| "output.mp4".into());
    let temp_output = out_dir.join(format!(".cg_tmp_{tag}_{file_name}"));
    let mut mux_args = container_mux_args(output_path);
    if let Some(game) = game {
        // MP4 needs the mdta metadata format for custom keys. Matroska supports them directly.
        if let [_, flags] = mux_args.as_mut_slice() {
            flags.push_str("+use_metadata_tags");
        }
        mux_args.extend(["-metadata".into(), format!("cutgut_game={game}")]);
    }
    // Standard container tag marking an edited export (0.4.1+). Harmless
    // for containers that ignore unknown metadata keys.
    mux_args.extend(["-metadata".into(), "comment=cutgut:edited".to_string()]);
    mux_args.push(temp_output.to_string_lossy().into_owned());
    let stats_base = std::env::temp_dir().join(format!("cg_stats_{tag}"));

    let mut cleanup: Vec<PathBuf> = vec![
        temp_output.clone(),
        PathBuf::from(format!("{}-0.log", stats_base.to_string_lossy())),
        PathBuf::from(format!("{}-0.log.mbtree", stats_base.to_string_lossy())),
        PathBuf::from(format!("{}.log", stats_base.to_string_lossy())),
        PathBuf::from(format!("{}.log.mbtree", stats_base.to_string_lossy())),
    ];

    let result = (|| -> Result<PathBuf, String> {
        // Fast lossless remux path
        if plan.is_remux {
            progress(&ProgressUpdate {
                stage: i18n::t("stage_remux").to_string(),
                percent: 30.0,
                speed: i18n::t("speed_direct").to_string(),
                fps: 0.0,
                eta_s: 0.5,
                elapsed_s: 0.1,
            });

            // A copied 5.1 track is not what the plan promised, and some
            // platforms reject it. The video still stays a copy; only the audio
            // is re-encoded, which costs a fraction of a second.
            // An explicit track selection (multi-track recorder clips) is
            // honoured with per-stream mapping; the video still stays a
            // copy and the chosen audio tracks are copied untouched.
            // Mixing several tracks cannot be copied, so only the audio is
            // re-encoded (summed into one stereo stream) and the video
            // stays a copy, exactly like the 5.1 case below.
            let mix_selected: Option<&Vec<u32>> = match (&plan.include_audio, plan.audio_mode) {
                (Some(selected), AudioTrackMode::Mix) if selected.len() > 1 => Some(selected),
                _ => None,
            };
            let remux_selected = plan.include_audio.clone().unwrap_or_else(|| vec![0]);
            let remux_channels = selected_audio_channels(&video_info, &remux_selected);
            let remux_needs_reencode = remux_channels.iter().any(|channels| *channels > 2);
            let mut codec_args: Vec<String> = if let Some(selected) = mix_selected {
                vec![
                    "-map".into(),
                    "0:v:0".into(),
                    "-filter_complex".into(),
                    audio_mix_filter(selected, plan.include_audio_gains.as_deref(), dur_s),
                    "-map".into(),
                    "[aout]".into(),
                    "-c:v".into(),
                    "copy".into(),
                    "-c:a".into(),
                    "aac".into(),
                    "-b:a".into(),
                    format!("{a_kbps}k"),
                    "-ac".into(),
                    "2".into(),
                ]
            } else if let Some(selected) = &plan.include_audio {
                let gains = plan.include_audio_gains.as_deref();
                if !selected.is_empty() && (gains_active(gains) || remux_needs_reencode) {
                    // A volume change or a multichannel input cannot be
                    // stream-copied safely: re-encode only the audio through
                    // per-track filters; the video still stays a copy.
                    let per_stream = a_kbps;
                    let mut args = vec![
                        "-map".to_string(),
                        "0:v:0".to_string(),
                        "-filter_complex".to_string(),
                        audio_gain_chain(selected, gains),
                    ];
                    for index in 0..selected.len() {
                        args.push("-map".into());
                        args.push(format!("[ag{index}]"));
                    }
                    args.extend([
                        "-c:v".to_string(),
                        "copy".to_string(),
                        "-c:a".to_string(),
                        "aac".to_string(),
                        "-b:a".to_string(),
                        format!("{per_stream}k"),
                    ]);
                    args
                } else {
                    let mut args = vec!["-map".to_string(), "0:v:0".to_string()];
                    for ordinal in selected {
                        args.push("-map".into());
                        args.push(format!("0:a:{ordinal}"));
                    }
                    args.extend(["-c:v".to_string(), "copy".to_string()]);
                    if selected.is_empty() {
                        args.push("-an".into());
                    } else {
                        args.extend(["-c:a".to_string(), "copy".to_string()]);
                    }
                    args
                }
            } else if has_audio && video_info.audio_channels > 2 {
                let mut args = vec!["-c:v".to_string(), "copy".to_string()];
                args.extend(build_audio_stream_args(has_audio, a_kbps));
                args
            } else {
                vec!["-c".to_string(), "copy".to_string()]
            };
            downmix_multichannel_outputs(&mut codec_args, &remux_channels);

            let mut args: Vec<String> = vec!["-y".into(), "-hide_banner".into()];
            // Use an output duration, not input-side `-to`. In particular the
            // mixed-audio graph contains apad; an unbounded output lets that
            // filter run away when the input timestamps start at a negative
            // AAC priming offset.
            args.extend(video_trim_args(input_path, start_s, dur_s));
            args.extend(codec_args);
            args.extend(mux_args.iter().cloned());

            if let Ok(out) = run_process_timeout(&ffmpeg, &args, REMUX_TIMEOUT) {
                if out.status.success() && temp_output.exists() {
                    let size = std::fs::metadata(&temp_output)
                        .map(|m| m.len())
                        .unwrap_or(0) as i64;
                    // A whole-clip copy has nothing to verify; a trimmed one does.
                    let trimmed = start_s > 0.05 || end_s < video_info.duration - 0.05;
                    let exact = !trimmed || trim_is_exact(&temp_output, dur_s, video_info.fps);
                    if size > 1000 && size <= hard_limit_bytes && exact {
                        replace_file(&temp_output, Path::new(output_path))?;
                        copy_modified_time(Path::new(input_path), Path::new(output_path));
                        progress(&ProgressUpdate {
                            stage: i18n::t("stage_done").to_string(),
                            percent: 100.0,
                            speed: i18n::t("speed_direct").to_string(),
                            fps: 0.0,
                            eta_s: 0.0,
                            elapsed_s: 0.2,
                        });
                        return Ok(PathBuf::from(output_path));
                    }
                }
            }
            // The copy stays a copy only when the cut really landed on a keyframe.
            // Anything else falls through to a re-encode, which is frame accurate.
            if temp_output.exists() {
                let _ = std::fs::remove_file(&temp_output);
            }
        }

        let is_vaapi = is_vaapi_encoder(&encoder_name);
        let vaapi_args: Vec<String> = if is_vaapi {
            vaapi_device()
                .map(|device| vec!["-vaapi_device".into(), device])
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let vf_args: Vec<String> = if is_vaapi {
            let chain = match &filter_str {
                Some(f) => format!("{f},format=nv12,hwupload"),
                None => "format=nv12,hwupload".to_string(),
            };
            vec!["-vf".into(), chain]
        } else {
            match &filter_str {
                Some(f) => vec!["-vf".into(), f.clone()],
                None => Vec::new(),
            }
        };
        // A tone-mapped export is plain SDR, so it has to say so: untagged frames
        // are guessed by players, and players guess badly.
        let color_args: Vec<String> = if plan.hdr_tonemapped {
            [
                "-colorspace",
                "bt709",
                "-color_primaries",
                "bt709",
                "-color_trc",
                "bt709",
            ]
            .iter()
            .map(|s| s.to_string())
            .collect()
        } else {
            Vec::new()
        };
        let mut audio_args = if has_audio {
            build_audio_stream_args_for_mode(
                plan.include_audio.as_deref().unwrap_or(&[0]),
                a_kbps,
                plan.audio_mode,
                plan.include_audio_gains.as_deref(),
                dur_s,
            )
        } else {
            build_audio_stream_args(false, a_kbps)
        };
        if has_audio {
            let selected = plan.include_audio.clone().unwrap_or_else(|| vec![0]);
            let channels = selected_audio_channels(&video_info, &selected);
            downmix_multichannel_outputs(&mut audio_args, &channels);
        }

        let mut current_vkbps = plan.video_kbps;
        let max_attempts = 3i32;
        let mut attempt = 1i32;

        while attempt <= max_attempts {
            if cancel.is_cancelled() {
                return Err(i18n::t("err_cancelled").to_string());
            }

            let is_retry = attempt > 1;
            let hw_desc = if encoder_name.contains("nvenc") {
                format!("NVIDIA NVENC {}", actual_codec.upper())
            } else if encoder_name.contains("amf") {
                format!("AMD AMF {}", actual_codec.upper())
            } else if is_vaapi {
                format!("VA-API {}", actual_codec.upper())
            } else {
                format!("CPU {}", actual_codec.upper())
            };
            let stage_prefix = if is_retry {
                format!(
                    "{} {attempt}/{max_attempts}) - {encoder_name}",
                    i18n::t("stage_size_fix")
                )
            } else {
                format!("{} {hw_desc}", i18n::t("stage_compress"))
            };

            let is_cpu_2pass = (encoder_name.contains("x264")
                || encoder_name.contains("x265")
                || encoder_name == "libsvtav1")
                && speed_choice == "hq";

            // Input-side seek, so a clip taken from the end of a long recording
            // does not decode everything before it (measured: ~1.2 s saved per
            // job on a 1080p60 source, once per pass).
            let common = video_trim_args(input_path, start_s, dur_s);

            if is_cpu_2pass {
                let stats = stats_base.to_string_lossy().to_string();
                let pass1 = build_encoder_video_args(
                    &encoder_name,
                    current_vkbps,
                    &speed_choice,
                    1,
                    &stats,
                );
                let mut args: Vec<String> = vec![
                    "-y".into(),
                    "-hide_banner".into(),
                    "-progress".into(),
                    "pipe:1".into(),
                ];
                args.extend(common.clone());
                args.extend(vf_args.clone());
                args.extend(color_args.clone());
                args.extend(pass1);
                args.extend(["-an".into(), "-f".into(), "null".into(), "-".into()]);

                run_ffmpeg_progress(
                    args,
                    dur_s,
                    &format!("{stage_prefix} [{} 1/2]", i18n::t("stage_pass")),
                    progress,
                    cancel,
                    0.35,
                    0.0,
                )?;

                if cancel.is_cancelled() {
                    return Err(i18n::t("err_cancelled").to_string());
                }

                let pass2 = build_encoder_video_args(
                    &encoder_name,
                    current_vkbps,
                    &speed_choice,
                    2,
                    &stats,
                );
                let mut args: Vec<String> = vec![
                    "-y".into(),
                    "-hide_banner".into(),
                    "-progress".into(),
                    "pipe:1".into(),
                ];
                args.extend(vaapi_args.clone());
                args.extend(common);
                args.extend(vf_args.clone());
                args.extend(color_args.clone());
                args.extend(pass2);
                args.extend(audio_args.clone());
                args.extend(mux_args.iter().cloned());

                run_ffmpeg_progress(
                    args,
                    dur_s,
                    &format!("{stage_prefix} [{} 2/2]", i18n::t("stage_pass")),
                    progress,
                    cancel,
                    0.65,
                    35.0,
                )?;
            } else {
                let single = build_encoder_video_args(
                    &encoder_name,
                    current_vkbps,
                    &speed_choice,
                    0,
                    &stats_base.to_string_lossy(),
                );
                let mut args: Vec<String> = vec![
                    "-y".into(),
                    "-hide_banner".into(),
                    "-progress".into(),
                    "pipe:1".into(),
                ];
                args.extend(vaapi_args.clone());
                args.extend(common);
                args.extend(vf_args.clone());
                args.extend(color_args.clone());
                args.extend(single);
                args.extend(audio_args.clone());
                args.extend(mux_args.iter().cloned());

                run_ffmpeg_progress(args, dur_s, &stage_prefix, progress, cancel, 1.0, 0.0)?;
            }

            if !temp_output.exists() {
                return Err(i18n::t("err_encode_not_created").to_string());
            }

            let actual_size = std::fs::metadata(&temp_output)
                .map(|m| m.len())
                .unwrap_or(0) as i64;

            match output_size_decision(actual_size, hard_limit_bytes, attempt, max_attempts) {
                OutputSizeDecision::Accept => {
                    if actual_size < 1000 {
                        return Err(i18n::t("err_encode_corrupt").to_string());
                    }
                    replace_file(&temp_output, Path::new(output_path))?;
                    copy_modified_time(Path::new(input_path), Path::new(output_path));
                    return Ok(PathBuf::from(output_path));
                }
                OutputSizeDecision::Retry => {
                    let _ = std::fs::remove_file(&temp_output);
                    let fixed_overhead = audio_bytes + overhead_bytes;
                    current_vkbps = corrected_video_kbps(
                        current_vkbps,
                        actual_size,
                        fixed_overhead,
                        hard_limit_bytes,
                        attempt,
                    );
                    attempt += 1;
                }
                OutputSizeDecision::Fail => {
                    let _ = std::fs::remove_file(&temp_output);
                    return Err(i18n::fill(
                        i18n::t("err_output_too_large"),
                        &[
                            &plan::format_size_for_unit(actual_size.max(0) as u64, unit),
                            &format_target_for_unit(target_mb, unit),
                            &plan::format_size_for_unit(hard_limit_bytes.max(0) as u64, unit),
                            &max_attempts.to_string(),
                            actual_codec.upper(),
                            i18n::t("err_encode_too_large"),
                        ],
                    ));
                }
            }
        }

        Err(i18n::t("err_encode_failed").to_string())
    })();

    for path in cleanup.drain(..) {
        if path.exists() {
            let _ = std::fs::remove_file(path);
        }
    }

    result
}

// ---------------------------------------------------------------------------
// Audio encoding
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
pub fn encode_audio(
    input_path: &str,
    output_path: &str,
    start_s: f64,
    end_s: f64,
    target_mb: Option<f64>,
    audio_format: &str,
    bitrate_kbps: Option<i32>,
    include_audio: Option<&[u32]>,
    progress: &mut dyn FnMut(&ProgressUpdate),
    cancel: &CancellationToken,
) -> Result<PathBuf, String> {
    encode_audio_mode(
        input_path,
        output_path,
        start_s,
        end_s,
        target_mb,
        SizeUnit::Megabyte,
        audio_format,
        bitrate_kbps,
        include_audio,
        None,
        AudioTrackMode::Separate,
        progress,
        cancel,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn encode_audio_mode(
    input_path: &str,
    output_path: &str,
    start_s: f64,
    end_s: f64,
    target_mb: Option<f64>,
    unit: SizeUnit,
    audio_format: &str,
    bitrate_kbps: Option<i32>,
    include_audio: Option<&[u32]>,
    include_audio_gains: Option<&[f32]>,
    audio_mode: AudioTrackMode,
    progress: &mut dyn FnMut(&ProgressUpdate),
    cancel: &CancellationToken,
) -> Result<PathBuf, String> {
    if !Path::new(input_path).exists() {
        return Err(format!("{}: {input_path}", i18n::t("err_input_not_found")));
    }
    if end_s <= start_s {
        return Err(i18n::t("err_end_before_start").to_string());
    }
    if same_file(input_path, output_path) {
        return Err(i18n::t("err_output_is_source").to_string());
    }

    let video_info = crate::media::probe_video_strict(input_path)?;
    let mut plan: AudioPlan = plan::calculate_audio_plan(
        &video_info,
        start_s,
        end_s,
        target_mb,
        unit,
        audio_format,
        bitrate_kbps,
    )?;
    plan.include_audio = include_audio.map(|selected| selected.to_vec());
    plan::validate_audio_stream_selection(&video_info, include_audio)?;
    plan.include_audio_gains = include_audio_gains.map(|gains| gains.to_vec());
    plan.audio_mode = audio_mode;
    if !plan.has_audio {
        return Err(i18n::t("err_no_audio_track").to_string());
    }

    let out_dir = Path::new(output_path)
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| PathBuf::from("."));
    std::fs::create_dir_all(&out_dir).map_err(|e| e.to_string())?;

    let tag = temp_tag();
    let file_name = Path::new(output_path)
        .file_name()
        .map(|f| f.to_string_lossy().to_string())
        .unwrap_or_else(|| "output.m4a".into());
    let temp_output = out_dir.join(format!(".cg_tmp_{tag}_{file_name}"));

    let dur_s = plan.duration_s;
    let mut kbps = plan.audio_kbps;
    let hard_limit = plan.hard_limit_bytes;
    let codec = plan.codec.clone();
    let fmt = plan.format.clone();
    // Audio-only formats hold one stream: `Mix` sums every selected track
    // into it, `Separate` keeps the historical first-selected track. An
    // explicit empty selection has nothing to put in the file.
    let selected: Vec<u32> = match &plan.include_audio {
        Some(selected) => selected.clone(),
        None => vec![0],
    };
    if selected.is_empty() {
        return Err(i18n::t("err_no_audio_track").to_string());
    }
    let gains = plan.include_audio_gains.as_deref();
    let mix_filter = (audio_mode == AudioTrackMode::Mix && selected.len() > 1)
        .then(|| audio_mix_filter(&selected, gains, dur_s));
    // The single extracted track still rides a volume filter when its
    // gain is off 100%; at exactly 100% the plain mapping is untouched.
    let first_gain = gain_at(gains, 0);
    let single_gain_filter =
        (mix_filter.is_none() && (first_gain - 100.0).abs() > 0.01).then(|| {
            format!(
                "[0:a:{}]{AUDIO_PTS_NORMALIZE},volume={}[aout]",
                selected[0],
                gain_literal(first_gain)
            )
        });
    let audio_map = format!("0:a:{}", selected.first().copied().unwrap_or(0));

    let result = (|| -> Result<PathBuf, String> {
        let mut attempt = 1;
        loop {
            if cancel.is_cancelled() {
                return Err(i18n::t("err_cancelled").to_string());
            }

            let mut args: Vec<String> = vec![
                "-y".into(),
                "-hide_banner".into(),
                "-progress".into(),
                "pipe:1".into(),
            ];
            // Keep the same output-duration bound as video exports. The mix
            // filter is finite on its own too, but `-t` also covers single
            // track exports and protects against future filter changes.
            args.extend(video_trim_args(input_path, start_s, dur_s));
            if let Some(filter) = &mix_filter {
                args.extend([
                    "-filter_complex".into(),
                    filter.clone(),
                    "-map".into(),
                    "[aout]".into(),
                ]);
            } else if let Some(filter) = &single_gain_filter {
                args.extend([
                    "-filter_complex".into(),
                    filter.clone(),
                    "-map".into(),
                    "[aout]".into(),
                ]);
            } else {
                args.extend(["-map".into(), audio_map.clone()]);
                // The plain audio-only mapping has no filter graph yet;
                // normalize its timestamps before the AAC/Opus encoder.
                args.extend(["-af".into(), AUDIO_PTS_NORMALIZE.into()]);
            }
            args.extend([
                "-vn".into(),
                "-sn".into(),
                "-dn".into(),
                "-c:a".into(),
                codec.clone(),
                "-b:a".into(),
                format!("{kbps}k"),
            ]);
            if mix_filter.is_some() {
                args.extend(["-ac".into(), "2".into()]);
            }
            // Audio-only exports contain one output stream: either the mix
            // (already stereo) or the first selected track. Downmix that
            // track when its source is multichannel, without changing mono.
            let output_channels = selected_audio_channels(&video_info, &selected[..1]);
            downmix_multichannel_outputs(&mut args, &output_channels);
            if fmt == "opus" {
                args.extend(["-vbr".into(), "on".into()]);
            }
            args.extend(container_mux_args(&temp_output.to_string_lossy()));
            args.extend(["-metadata".into(), "comment=cutgut:edited".to_string()]);
            args.push(temp_output.to_string_lossy().to_string());

            run_ffmpeg_progress(
                args,
                dur_s,
                &format!("{}{})", i18n::t("stage_audio_export"), fmt.to_uppercase()),
                progress,
                cancel,
                1.0,
                0.0,
            )?;

            if !temp_output.exists() {
                return Err(i18n::t("err_audio_not_created").to_string());
            }
            let actual_size = std::fs::metadata(&temp_output)
                .map(|m| m.len())
                .unwrap_or(0) as i64;
            if actual_size < 256 {
                return Err(i18n::t("err_audio_empty").to_string());
            }

            let within_limit = match hard_limit {
                Some(limit) => actual_size <= limit,
                None => true,
            };

            if within_limit {
                replace_file(&temp_output, Path::new(output_path))?;
                copy_modified_time(Path::new(input_path), Path::new(output_path));
                return Ok(PathBuf::from(output_path));
            }

            if attempt >= 2 {
                return Err(i18n::fill(
                    i18n::t("err_audio_too_large"),
                    &[
                        &plan::format_size_for_unit(actual_size.max(0) as u64, unit),
                        &format_target_for_unit(target_mb.unwrap_or(0.0), unit),
                        i18n::t("err_audio_too_large_advice"),
                    ],
                ));
            }

            kbps = ((kbps as f64 * 0.92) as i32).max(16);
            attempt += 1;
            let _ = std::fs::remove_file(&temp_output);
        }
    })();

    if temp_output.exists() {
        let _ = std::fs::remove_file(&temp_output);
    }
    result
}

// ---------------------------------------------------------------------------
// Cleanup policies
// ---------------------------------------------------------------------------

#[cfg(windows)]
fn send_to_recycle_bin(path: &Path, warn_permanent: bool) -> bool {
    use std::os::windows::ffi::OsStrExt;

    #[repr(C)]
    struct ShFileOpStructW {
        hwnd: *mut core::ffi::c_void,
        w_func: u32,
        p_from: *const u16,
        p_to: *const u16,
        f_flags: u16,
        f_any_operations_aborted: i32,
        h_name_mappings: *mut core::ffi::c_void,
        lpsz_progress_title: *const u16,
    }

    #[link(name = "shell32")]
    extern "system" {
        fn SHFileOperationW(op: *mut ShFileOpStructW) -> i32;
    }

    const FO_DELETE: u32 = 3;
    const FOF_ALLOWUNDO: u16 = 0x0040;
    const FOF_NOCONFIRMATION: u16 = 0x0010;
    const FOF_SILENT: u16 = 0x0004;
    const FOF_WANTNUKEWARNING: u16 = 0x4000;

    let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
    wide.push(0);
    wide.push(0);

    let mut op = ShFileOpStructW {
        hwnd: std::ptr::null_mut(),
        w_func: FO_DELETE,
        p_from: wide.as_ptr(),
        p_to: std::ptr::null(),
        f_flags: FOF_ALLOWUNDO
            | FOF_NOCONFIRMATION
            | FOF_SILENT
            | if warn_permanent {
                FOF_WANTNUKEWARNING
            } else {
                0
            },
        f_any_operations_aborted: 0,
        h_name_mappings: std::ptr::null_mut(),
        lpsz_progress_title: std::ptr::null(),
    };

    let res = unsafe { SHFileOperationW(&mut op) };
    res == 0 && op.f_any_operations_aborted == 0 && !path.exists()
}

#[cfg(not(windows))]
fn send_to_recycle_bin(path: &Path, _warn_permanent: bool) -> bool {
    let Some(target) = path.to_str() else {
        return false;
    };
    // No shell API to call: the desktop's own trash mover does it. `gio
    // trash` implements the freedesktop.org trash spec through GIO;
    // `kioclient5` is KDE's mover for setups without a working GIO trash.
    let attempts: [(&str, Vec<String>); 2] = [
        ("gio", vec!["trash".into(), target.into()]),
        (
            "kioclient5",
            vec!["move".into(), target.into(), "trash:/".into()],
        ),
    ];
    attempts.iter().any(|(program, args)| {
        run_process(program, args).is_ok_and(|out| out.status.success()) && !path.exists()
    })
}

#[cfg(windows)]
fn powershell_recycle(path: &Path) -> bool {
    let escaped = path.to_string_lossy().replace('\'', "''");
    let script = format!(
        "Add-Type -AssemblyName Microsoft.VisualBasic; \
         [Microsoft.VisualBasic.FileIO.FileSystem]::DeleteFile('{escaped}', \
         'OnlyErrorDialogs', 'SendToRecycleBin')"
    );
    let args: Vec<String> = vec![
        "-NoProfile".into(),
        "-NonInteractive".into(),
        "-Command".into(),
        script,
    ];
    if let Ok(out) = run_process("powershell", &args) {
        out.status.success() && !path.exists()
    } else {
        false
    }
}

/// Sends a file to the desktop's trash (with a PowerShell fallback on
/// Windows).
pub fn recycle_path(path: &str) -> bool {
    let p = Path::new(path);
    if !p.exists() {
        return true;
    }
    if send_to_recycle_bin(p, false) {
        return true;
    }
    #[cfg(windows)]
    {
        powershell_recycle(p)
    }
    #[cfg(not(windows))]
    {
        false
    }
}

pub fn cleanup_source_file(
    input_path: &str,
    output_path: &str,
    policy: &str,
) -> Result<String, String> {
    if policy == "never" {
        return Ok(i18n::t("cleanup_kept").to_string());
    }
    if input_path.is_empty() || output_path.is_empty() {
        return Err(i18n::t("err_no_path").to_string());
    }
    if same_file(input_path, output_path) {
        return Err(i18n::t("err_same_path").to_string());
    }
    if !Path::new(input_path).exists() {
        return Ok(i18n::t("err_source_missing").to_string());
    }
    if !Path::new(output_path).exists() {
        return Err(i18n::t("err_output_missing").to_string());
    }

    match policy {
        "trash" => {
            let absolute = std::path::absolute(input_path).map_err(|error| error.to_string())?;
            if send_to_recycle_bin(&absolute, true) {
                return Ok(i18n::t("cleanup_trashed").to_string());
            }
            Err(i18n::t("err_trash_failed").to_string())
        }
        "delete_permanently" => std::fs::remove_file(input_path)
            .map(|_| i18n::t("cleanup_deleted").to_string())
            .map_err(|e| format!("{} {e}", i18n::t("err_delete_failed"))),
        other => Err(format!("{}: {other}", i18n::t("err_unknown_policy"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probe_failure_reason_prefers_the_encoder_complaint() {
        let stderr = "[av1_nvenc @ 0x1] YUV444P not supported\n\
                      [vost#0:0/av1_nvenc @ 0x2] Error while opening encoder - maybe incorrect parameters.\n";
        assert_eq!(probe_failure_reason(stderr), "YUV444P not supported");
        // With nothing specific, the trailer or the last line still speaks.
        assert_eq!(probe_failure_reason("something broke\n"), "something broke");
        assert_eq!(probe_failure_reason("  "), "ffmpeg gave no reason");
    }

    #[test]
    fn discord_resolver_uses_hardware_before_av1_cpu_fallback() {
        let mut probed = Vec::new();
        let resolved = resolve_discord_encoder_with(VideoCodec::Av1, |name| {
            probed.push(name.to_string());
            name == "hevc_amf"
        });
        assert_eq!(resolved.encoder_name, "hevc_amf");
        assert_eq!(resolved.codec, VideoCodec::Hevc);
        assert!(resolved.is_hardware);
        assert!(resolved.is_fallback);
        assert_eq!(probed, ["av1_nvenc", "av1_amf", "hevc_nvenc", "hevc_amf"]);
        assert!(!probed.iter().any(|name| name == "libsvtav1"));
    }

    #[test]
    fn discord_resolver_keeps_av1_amf_ahead_of_other_codecs() {
        let mut probed = Vec::new();
        let resolved = resolve_discord_encoder_with(VideoCodec::Av1, |name| {
            probed.push(name.to_string());
            name == "av1_amf"
        });
        assert_eq!(resolved.encoder_name, "av1_amf");
        assert_eq!(resolved.codec, VideoCodec::Av1);
        assert!(!resolved.is_fallback);
        assert_eq!(probed, ["av1_nvenc", "av1_amf"]);
    }

    #[test]
    fn discord_resolver_probes_cpu_only_after_all_hardware_candidates() {
        let mut probed = Vec::new();
        let resolved = resolve_discord_encoder_with(VideoCodec::Av1, |name| {
            probed.push(name.to_string());
            name == "libsvtav1"
        });
        assert_eq!(resolved.encoder_name, "libsvtav1");
        assert!(!resolved.is_hardware);
        assert!(resolved.is_fallback);
        assert!(resolved
            .fallback_reason
            .as_deref()
            .is_some_and(|reason| reason.contains("No hardware NVENC/AMF")));
        assert_eq!(
            &probed[..6],
            [
                "av1_nvenc",
                "av1_amf",
                "hevc_nvenc",
                "hevc_amf",
                "h264_nvenc",
                "h264_amf",
            ]
        );
        assert_eq!(probed[6], "libsvtav1");
    }

    #[test]
    fn stderr_tail_never_splits_a_multibyte_character() {
        // FFmpeg echoes paths, and Windows user names are frequently non-ASCII:
        // slicing this by byte length used to panic inside the stderr thread.
        let line = "[mov @ 0x1] Error opening C:\\Users\\użytkownik\\Zażółć gęślą jaźń.mp4";
        let tail = tail_chars(line, 12);
        assert_eq!(tail.chars().count(), 12);
        assert!(line.ends_with(tail));
        assert!(tail.is_char_boundary(0));

        // Every window length must stay on a character boundary.
        for max in 0..=line.chars().count() + 2 {
            let tail = tail_chars(line, max);
            assert!(tail.chars().count() <= max);
            assert!(line.ends_with(tail));
        }
    }

    #[test]
    fn below_normal_creation_flags_keep_no_window() {
        let flags = below_normal_creation_flags();
        assert_eq!(flags & CREATE_NO_WINDOW, CREATE_NO_WINDOW);
        assert_eq!(
            flags & BELOW_NORMAL_PRIORITY_CLASS,
            BELOW_NORMAL_PRIORITY_CLASS
        );
        // And the helper really is buildable (flags are set through
        // the std CommandExt path on Windows).
        let _ = below_normal_command("ffmpeg");
    }

    #[test]
    fn short_stderr_is_returned_unchanged() {
        assert_eq!(tail_chars("błąd", 1800), "błąd");
        assert_eq!(tail_chars("", 1800), "");
    }

    #[test]
    fn video_seek_is_an_input_option_and_uses_a_length_not_a_timestamp() {
        let args = video_trim_args("in.mp4", 90.5, 12.25);
        let seek = args.iter().position(|arg| arg == "-ss").expect("-ss");
        let input = args.iter().position(|arg| arg == "-i").expect("-i");
        assert!(seek < input, "-ss must come before -i: {args:?}");
        assert_eq!(args[input + 1], "in.mp4");
        assert!(args.iter().any(|arg| arg == "-t"), "{args:?}");
        assert!(
            !args.iter().any(|arg| arg == "-to"),
            "-to is absolute and would trim at the wrong point: {args:?}"
        );
        assert_eq!(args.last().map(String::as_str), Some("12.250000"));
        assert_eq!(args[seek + 1], "90.500000");
    }

    #[test]
    fn video_seek_preserves_submillisecond_frame_boundaries() {
        let args = video_trim_args("in.mp4", 1.016667, 0.5);
        assert_eq!(args[1], "1.016667");
        assert_eq!(args.last().map(String::as_str), Some("0.500000"));
    }

    #[test]
    fn timeout_kills_a_hanging_process() {
        let (program, args) = if cfg!(windows) {
            (
                "cmd".to_string(),
                vec!["/C".to_string(), "ping -n 20 127.0.0.1 > nul".to_string()],
            )
        } else {
            (
                "sh".to_string(),
                vec!["-c".to_string(), "sleep 20".to_string()],
            )
        };
        let started = Instant::now();
        let result = run_process_timeout(&program, &args, Duration::from_millis(250));
        assert!(result.is_err(), "a hanging process must not report success");
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "the timeout did not cut the wait short"
        );
    }

    #[test]
    fn output_over_the_cap_is_an_error_not_a_flood() {
        let (program, args) = if cfg!(windows) {
            (
                "cmd".to_string(),
                vec![
                    "/C".to_string(),
                    "for /L %i in (1,1,200) do @echo 0123456789".to_string(),
                ],
            )
        } else {
            (
                "sh".to_string(),
                vec![
                    "-c".to_string(),
                    "i=0; while [ $i -lt 200 ]; do echo 0123456789; i=$((i + 1)); done".to_string(),
                ],
            )
        };
        let result = run_process_timeout_capped(&program, &args, Duration::from_secs(30), 1024);
        match result {
            Err(error) => assert!(error.contains("exceeded"), "unexpected error: {error}"),
            Ok(out) => panic!(
                "a flooding process must fail, got {} stdout bytes",
                out.stdout.len()
            ),
        }
    }

    #[test]
    fn timeout_returns_output_of_a_fast_process() {
        let (program, args) = if cfg!(windows) {
            (
                "cmd".to_string(),
                vec!["/C".to_string(), "echo hej".to_string()],
            )
        } else {
            (
                "sh".to_string(),
                vec!["-c".to_string(), "echo hej".to_string()],
            )
        };
        let out = run_process_timeout(&program, &args, Duration::from_secs(30)).expect("output");
        assert!(out.status.success());
        assert!(String::from_utf8_lossy(&out.stdout).contains("hej"));
    }

    #[test]
    fn nvenc_args_include_vbr_buffers() {
        let args = build_encoder_video_args("h264_nvenc", 2000, "hq", 0, "stats");
        let joined = args.join(" ");
        assert!(joined.contains("-rc:v vbr"));
        assert!(joined.contains("-b:v 2000k"));
        assert!(joined.contains("-maxrate 3000k"));
        assert!(joined.contains("-bufsize 4000k"));
    }

    #[test]
    fn vaapi_args_use_vbr_without_software_pix_fmt() {
        for encoder in ["h264_vaapi", "hevc_vaapi", "av1_vaapi"] {
            let args = build_encoder_video_args(encoder, 2000, "balanced", 0, "stats");
            let joined = args.join(" ");
            assert!(joined.contains(&format!("-c:v {encoder}")), "{joined}");
            assert!(joined.contains("-rc_mode VBR"), "{joined}");
            assert!(joined.contains("-b:v 2000k"), "{joined}");
            assert!(joined.contains("-maxrate 3000k"), "{joined}");
            assert!(joined.contains("-bufsize 4000k"), "{joined}");
            assert!(!joined.contains("-pix_fmt"), "{joined}");
        }
    }

    #[test]
    fn nvenc_tune_values_are_valid_for_every_speed() {
        // `-tune fast`/`medium` are x264 preset names; NVENC rejects them
        // at encode start. Speed must come from `-preset` p1-p7 instead.
        for (speed, preset) in [("hq", "p6"), ("balanced", "p4"), ("fast", "p3")] {
            for encoder in ["h264_nvenc", "hevc_nvenc", "av1_nvenc"] {
                let args = build_encoder_video_args(encoder, 2000, speed, 0, "stats");
                let joined = args.join(" ");
                assert!(
                    !joined.contains("-tune fast"),
                    "{encoder}/{speed}: {joined}"
                );
                assert!(
                    !joined.contains("-tune medium"),
                    "{encoder}/{speed}: {joined}"
                );
                assert!(
                    joined.contains(&format!("-preset {preset}")),
                    "{encoder}/{speed}: {joined}"
                );
            }
        }
        // The balanced speed keeps the explicit hq tune; fast omits `-tune`
        // (and the probed quality set for non-hq speeds never adds one).
        let balanced =
            build_encoder_video_args("h264_nvenc", 2000, "balanced", 0, "stats").join(" ");
        assert!(balanced.contains("-tune hq"), "{balanced}");
        let fast = build_encoder_video_args("h264_nvenc", 2000, "fast", 0, "stats").join(" ");
        assert!(!fast.contains("-tune"), "{fast}");
    }

    #[test]
    fn x264_two_pass_args() {
        let p1 = build_encoder_video_args("libx264", 1500, "hq", 1, "base").join(" ");
        let p2 = build_encoder_video_args("libx264", 1500, "hq", 2, "base").join(" ");
        assert!(p1.contains("-pass 1"));
        assert!(p1.contains("-passlogfile base"));
        assert!(p1.contains("-pix_fmt yuv420p"), "{p1}");
        assert!(p2.contains("-pass 2"));
        assert!(p2.contains("-maxrate"));
        assert!(p2.contains("-pix_fmt yuv420p"), "{p2}");
    }

    #[test]
    fn x265_two_pass_escapes_windows_stats_and_uses_sdr_pix_fmt() {
        let stats = r"C:\Users\malpi\cg_stats.log";
        let p1 = build_encoder_video_args("libx265", 1500, "hq", 1, stats).join(" ");
        let p2 = build_encoder_video_args("libx265", 1500, "hq", 2, stats).join(" ");
        let escaped = r"stats=C\:/Users/malpi/cg_stats.log";
        assert!(p1.contains(escaped), "{p1}");
        assert!(p2.contains(escaped), "{p2}");
        assert!(p1.contains("-pix_fmt yuv420p"), "{p1}");
        assert!(p2.contains("-pix_fmt yuv420p"), "{p2}");
    }

    #[test]
    fn x265_two_pass_real_encode_uses_temp_dir_stats() {
        if !ffmpeg_ready() || !test_encoder_support("libx265") {
            eprintln!("libx265 missing, skipping HEVC two-pass test");
            return;
        }
        let dir = scratch("hevc-two-pass");
        let stats = dir.join("x265.stats");
        let stats_text = stats.to_string_lossy().to_string();
        if cfg!(windows) {
            assert!(
                stats_text.contains(':'),
                "expected a drive-letter temp path: {stats_text}"
            );
        }
        let input = "testsrc2=size=64x64:rate=12:duration=0.5";
        let mut pass1 = vec![
            "-y".into(),
            "-hide_banner".into(),
            "-loglevel".into(),
            "error".into(),
            "-f".into(),
            "lavfi".into(),
            "-i".into(),
            input.into(),
        ];
        pass1.extend(build_encoder_video_args(
            "libx265",
            300,
            "hq",
            1,
            &stats_text,
        ));
        pass1.extend(["-an".into(), "-f".into(), "null".into(), "-".into()]);
        let output = run_process(&ffmpeg_path(), &pass1).expect("HEVC pass 1");
        assert!(
            output.status.success(),
            "HEVC pass 1: {}",
            String::from_utf8_lossy(&output.stderr)
        );

        let output_path = dir.join("hevc.mp4");
        let mut pass2 = vec![
            "-y".into(),
            "-hide_banner".into(),
            "-loglevel".into(),
            "error".into(),
            "-f".into(),
            "lavfi".into(),
            "-i".into(),
            input.into(),
        ];
        pass2.extend(build_encoder_video_args(
            "libx265",
            300,
            "hq",
            2,
            &stats_text,
        ));
        pass2.extend([
            "-an".into(),
            "-f".into(),
            "mp4".into(),
            output_path.to_string_lossy().into_owned(),
        ]);
        let output = run_process(&ffmpeg_path(), &pass2).expect("HEVC pass 2");
        assert!(
            output.status.success(),
            "HEVC pass 2: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(output_path.is_file());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn svtav1_two_pass_args() {
        let p1 = build_encoder_video_args("libsvtav1", 900, "hq", 1, "base").join(" ");
        let p2 = build_encoder_video_args("libsvtav1", 900, "hq", 2, "base").join(" ");
        assert!(p1.contains("-preset 5"));
        assert!(p1.contains("-pass 1"));
        assert!(p1.contains("-pix_fmt yuv420p"), "{p1}");
        assert!(p2.contains("-pass 2"));
        assert!(p2.contains("-pix_fmt yuv420p"), "{p2}");
    }

    #[test]
    fn container_mux_for_mp4() {
        assert_eq!(container_mux_args("a.mp4"), vec!["-movflags", "+faststart"]);
        assert_eq!(container_mux_args("a.MP4"), vec!["-movflags", "+faststart"]);
        assert!(container_mux_args("a.mkv").is_empty());
    }

    #[test]
    fn output_size_accepts_19_950_000_bytes_without_retry() {
        for attempt in 1..=2 {
            assert_eq!(
                output_size_decision(19_950_000, 20_000_000, attempt, 3),
                OutputSizeDecision::Accept
            );
        }
    }

    #[test]
    fn output_size_20_050_000_bytes_retries_and_corrects_bitrate() {
        assert_eq!(
            output_size_decision(20_050_000, 20_000_000, 1, 3),
            OutputSizeDecision::Retry
        );
        let corrected = corrected_video_kbps(2000, 20_050_000, 0, 20_000_000, 1);
        assert!(corrected < 2000);
        let larger_correction = corrected_video_kbps(2000, 25_000_000, 0, 20_000_000, 1);
        assert!(larger_correction < corrected);
    }

    #[test]
    fn output_size_over_limit_fails_on_third_attempt() {
        assert_eq!(
            output_size_decision(20_050_000, 20_000_000, 2, 3),
            OutputSizeDecision::Retry
        );
        assert_eq!(
            output_size_decision(20_050_000, 20_000_000, 3, 3),
            OutputSizeDecision::Fail
        );
    }

    #[test]
    fn selected_audio_tracks_keep_the_full_bitrate() {
        let both = build_audio_stream_args_selected(&[0, 1], 256, None).join(" ");
        assert!(both.contains(AUDIO_PTS_NORMALIZE), "{both}");
        assert!(both.contains("-map 0:a:0"), "{both}");
        assert!(both.contains("-map 0:a:1"), "{both}");
        assert!(both.contains("-b:a 256k"), "{both}");
        assert!(!both.contains("-ac 2"), "{both}");

        let mic_only = build_audio_stream_args_selected(&[1], 128, None).join(" ");
        assert!(mic_only.contains("-map 0:a:1"), "{mic_only}");
        assert!(!mic_only.contains("0:a:0"), "{mic_only}");
        assert!(mic_only.contains("-b:a 128k"), "{mic_only}");

        // The historical single-track export is byte-identical.
        assert_eq!(
            build_audio_stream_args_selected(&[0], 128, None),
            build_audio_stream_args(true, 128)
        );

        let silent = build_audio_stream_args_selected(&[], 128, None).join(" ");
        assert!(silent.contains("-an"), "{silent}");
    }

    #[test]
    fn mixed_tracks_sum_into_one_stereo_stream() {
        let mixed =
            build_audio_stream_args_for_mode(&[1, 2, 3], 96, AudioTrackMode::Mix, None, 10.0)
                .join(" ");
        assert!(mixed.contains("-map 0:v:0"), "{mixed}");
        assert!(
            mixed.contains("[am0][am1][am2]amix=inputs=3:duration=longest"),
            "{mixed}"
        );
        assert!(mixed.contains(AUDIO_MIX_INPUT_NORMALIZE), "{mixed}");
        assert!(
            mixed.contains(",apad=whole_dur=10.000,atrim=duration=10.000[aout]"),
            "{mixed}"
        );
        assert!(mixed.contains("-map [aout]"), "{mixed}");
        // The mix gets the whole budget, not a per-track split.
        assert!(mixed.contains("-b:a 96k"), "{mixed}");
        assert!(mixed.contains("-ac 2"), "{mixed}");
        // No per-track mapping leaks into the mixed output.
        assert!(!mixed.contains("-map 0:a:"), "{mixed}");

        // Separate mode keeps the selected mapping, and a single track is
        // untouched by the mode.
        assert_eq!(
            build_audio_stream_args_for_mode(&[1, 2], 96, AudioTrackMode::Separate, None, 10.0,),
            build_audio_stream_args_selected(&[1, 2], 96, None)
        );
        assert_eq!(
            build_audio_stream_args_for_mode(&[1], 96, AudioTrackMode::Mix, None, 10.0),
            build_audio_stream_args_selected(&[1], 96, None)
        );
        let silent =
            build_audio_stream_args_for_mode(&[], 96, AudioTrackMode::Mix, None, 10.0).join(" ");
        assert!(silent.contains("-an"), "{silent}");
    }

    #[test]
    fn audio_mix_filter_disables_normalization_for_all_export_paths() {
        let plain = audio_mix_filter(&[0, 1], None, 2.0);
        let gained = audio_mix_filter(&[0, 1], Some(&[50.0, 100.0]), 2.0);
        for filter in [plain, gained] {
            assert!(
                filter.contains("amix=inputs=2:duration=longest:dropout_transition=0:normalize=0"),
                "{filter}"
            );
            assert!(filter.contains("alimiter=limit=0.99:level=0"), "{filter}");
            assert!(filter.contains("aresample=async=1:first_pts=0"), "{filter}");
            assert!(filter.contains("asetpts=PTS-STARTPTS"), "{filter}");
            assert!(filter.contains("channel_layouts=stereo"), "{filter}");
            assert!(filter.contains("apad=whole_dur=2.000"), "{filter}");
            assert!(!filter.contains(",apad,"), "{filter}");
        }
    }

    #[test]
    fn mix_limiter_keeps_two_loud_tracks_below_full_scale() {
        if !ffmpeg_ready() || !supports_filter("alimiter") {
            eprintln!("ffmpeg/alimiter missing, skipping limiter test");
            return;
        }
        let args = [
            "-hide_banner",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:sample_rate=48000:duration=0.25",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=550:sample_rate=48000:duration=0.25",
            "-filter_complex",
            "[0:a]volume=8[a0];[1:a]volume=8[a1];[a0][a1]amix=inputs=2:duration=longest:normalize=0,alimiter=limit=0.99:level=0,volumedetect",
            "-f",
            "null",
            "-",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect::<Vec<_>>();
        let output = run_process(&ffmpeg_path(), &args).expect("run limiter fixture");
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        let max_volume = stderr
            .lines()
            .find_map(|line| {
                line.split("max_volume:")
                    .nth(1)
                    .and_then(|value| value.split_whitespace().next())
                    .and_then(|value| value.parse::<f64>().ok())
            })
            .expect("volumedetect max_volume");
        assert!(
            max_volume < 0.0,
            "limiter allowed clipping: {max_volume} dB\n{stderr}"
        );
    }

    #[test]
    fn track_gains_force_volume_filters_in_mix_and_separate() {
        // Mix: every selected track passes through its own volume filter
        // before the amix, including the ones still at 100%.
        let mixed = build_audio_stream_args_for_mode(
            &[1, 2, 3],
            96,
            AudioTrackMode::Mix,
            Some(&[50.0, 100.0, 150.0]),
            10.0,
        )
        .join(" ");
        assert!(mixed.contains("volume=0.5[am0]"), "{mixed}");
        assert!(mixed.contains("volume=1[am1]"), "{mixed}");
        assert!(mixed.contains("volume=1.5[am2]"), "{mixed}");
        assert!(
            mixed.contains("[am0][am1][am2]amix=inputs=3:duration=longest"),
            "{mixed}"
        );
        assert!(mixed.contains(AUDIO_MIX_INPUT_NORMALIZE), "{mixed}");
        assert!(
            mixed.contains(",apad=whole_dur=10.000,atrim=duration=10.000[aout]"),
            "{mixed}"
        );
        assert!(mixed.contains("-map [aout]"), "{mixed}");
        assert!(!mixed.contains("-map 0:a:"), "{mixed}");

        // Separate: tracks are mapped from the filtered labels and
        // re-encoded (a volume cannot stream-copy), each at the full rate.
        let separate = build_audio_stream_args_for_mode(
            &[1, 2],
            256,
            AudioTrackMode::Separate,
            Some(&[50.0, 100.0]),
            10.0,
        )
        .join(" ");
        assert!(separate.contains("volume=0.5[ag0]"), "{separate}");
        assert!(separate.contains("volume=1[ag1]"), "{separate}");
        assert!(separate.contains(AUDIO_PTS_NORMALIZE), "{separate}");
        assert!(separate.contains("-map [ag0]"), "{separate}");
        assert!(separate.contains("-map [ag1]"), "{separate}");
        assert!(separate.contains("-b:a 256k"), "{separate}");
        assert!(!separate.contains("-map 0:a:"), "{separate}");

        // A single lowered first track rides the legacy mapping plus a
        // normalized `-af` gain filter (not a second timestamp filter).
        let single = build_audio_stream_args_selected(&[0], 128, Some(&[50.0])).join(" ");
        assert!(single.contains("-af"), "{single}");
        assert!(
            single.contains("asetpts=PTS-STARTPTS,volume=0.5"),
            "{single}"
        );
        assert!(single.contains("-map 0:a:0?"), "{single}");

        // No gains (or all exactly 100%) keep the same mapping.
        assert_eq!(
            build_audio_stream_args_for_mode(
                &[1, 2, 3],
                96,
                AudioTrackMode::Mix,
                Some(&[100.0, 100.0, 100.0]),
                10.0,
            ),
            build_audio_stream_args_for_mode(&[1, 2, 3], 96, AudioTrackMode::Mix, None, 10.0,)
        );
        assert_eq!(
            build_audio_stream_args_selected(&[1, 2], 256, Some(&[100.0, 100.0])),
            build_audio_stream_args_selected(&[1, 2], 256, None)
        );
    }

    #[test]
    fn audio_is_downmixed_for_social_exports() {
        let args = build_audio_stream_args(true, 128).join(" ");
        assert!(args.contains("-ac 2"), "{args}");
        assert!(args.contains("-c:a aac"));
        assert!(args.contains(AUDIO_PTS_NORMALIZE), "{args}");
        assert!(!build_audio_stream_args(false, 128)
            .join(" ")
            .contains("-ac"));
    }

    #[test]
    fn only_multichannel_separate_outputs_are_downmixed() {
        let mut args = build_audio_stream_args_selected(&[0, 1, 2], 128, None);
        downmix_multichannel_outputs(&mut args, &[1, 8, 2]);
        let joined = args.join(" ");
        assert!(joined.contains("-ac:a:1 2"), "{joined}");
        assert!(!joined.contains("-ac:a:0 2"), "{joined}");
        assert!(!joined.contains("-ac:a:2 2"), "{joined}");

        let mut mono = build_audio_stream_args_selected(&[0], 128, None);
        downmix_multichannel_outputs(&mut mono, &[1]);
        assert!(!mono.join(" ").contains("-ac:a:0"));

        // The single-track builder already emits global -ac 2; do not add a
        // second, conflicting per-stream option.
        let mut single = build_audio_stream_args(true, 128);
        let before = single.clone();
        downmix_multichannel_outputs(&mut single, &[8]);
        assert_eq!(single, before);
    }

    #[test]
    fn mixed_padding_is_bounded_with_irregular_multichannel_input() {
        if !ffmpeg_ready()
            || !supports_filter("aresample")
            || !supports_filter("aformat")
            || !supports_filter("apad")
        {
            eprintln!("ffmpeg filters missing, skipping timestamp regression test");
            return;
        }
        let dir = scratch("mixed-timestamps");
        let input = dir.join("uneven.mkv");
        let fixture: Vec<String> = [
            "-y",
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=320x180:rate=24:duration=2",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:sample_rate=48000:duration=0.5",
            "-f",
            "lavfi",
            "-i",
            "anullsrc=channel_layout=7.1:sample_rate=48000",
            "-map",
            "0:v:0",
            "-map",
            "1:a:0",
            "-map",
            "2:a:0",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "aac",
            "-t",
            "2",
        ]
        .iter()
        .map(|s| s.to_string())
        .chain([input.to_string_lossy().into_owned()])
        .collect();
        let built = run_process(&ffmpeg_path(), &fixture).expect("build timestamp fixture");
        assert!(
            built.status.success(),
            "{}",
            String::from_utf8_lossy(&built.stderr)
        );

        // Deliberately omit output -t: this is the old remux/audio-only shape
        // that turned plain apad into an infinite audio stream. whole_dur must
        // make the filter finite even without that second line of defence.
        let out = dir.join("mixed.mp4");
        let args: Vec<String> = vec![
            "-y".into(),
            "-hide_banner".into(),
            "-loglevel".into(),
            "warning".into(),
            "-ss".into(),
            "0".into(),
            "-to".into(),
            "2".into(),
            "-i".into(),
            input.to_string_lossy().into_owned(),
            "-map".into(),
            "0:v:0".into(),
            "-filter_complex".into(),
            audio_mix_filter(&[0, 1], None, 2.0),
            "-map".into(),
            "[aout]".into(),
            "-c:v".into(),
            "copy".into(),
            "-c:a".into(),
            "aac".into(),
            "-b:a".into(),
            "96k".into(),
            "-ac".into(),
            "2".into(),
            "-movflags".into(),
            "+faststart".into(),
            "-f".into(),
            "mp4".into(),
            out.to_string_lossy().into_owned(),
        ];
        let output = run_process_timeout(&ffmpeg_path(), &args, Duration::from_secs(15))
            .expect("timestamp regression ffmpeg");
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let info = crate::media::probe_video_strict(&out.to_string_lossy()).expect("probe mix");
        assert_eq!(info.audio_streams.len(), 1);
        assert_eq!(info.audio_channels, 2, "7.1 input must be downmixed");
        let (_, duration) = crate::media::content_span(&out.to_string_lossy()).expect("span");
        assert!((duration - 2.0).abs() < 0.2, "duration {duration}");
        assert!(
            std::fs::metadata(&out).map(|m| m.len()).unwrap_or(0) < 5_000_000,
            "audio padding grew without bound"
        );

        // The same fixture through the application's separate-track path:
        // mono stays mono, while the 7.1 track is re-encoded as stereo rather
        // than being copied into MP4 with an incompatible layout.
        let separate = dir.join("separate.mp4");
        let mut progress = |_: &ProgressUpdate| {};
        encode_video_with_game_mode(
            &input.to_string_lossy(),
            &separate.to_string_lossy(),
            0.0,
            2.0,
            5.0,
            SizeUnit::Megabyte,
            "cpu_balanced",
            Some(VideoCodec::H264),
            "balanced",
            Some(false),
            None,
            None,
            Some(&[0, 1]),
            None,
            AudioTrackMode::Separate,
            &mut progress,
            &CancellationToken::new(),
        )
        .expect("separate multichannel export");
        let separate_info =
            crate::media::probe_video_strict(&separate.to_string_lossy()).expect("probe separate");
        assert_eq!(separate_info.audio_streams.len(), 2);
        assert_eq!(separate_info.audio_streams[0].channels, 1);
        assert_eq!(separate_info.audio_streams[1].channels, 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// End-to-end checks that need a real ffmpeg: they build a tiny clip and run
    /// the same code the app runs, so a broken cut or a blown size limit fails
    /// here instead of in a user's export.
    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("cutgut-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch dir");
        dir
    }

    fn ffmpeg_ready() -> bool {
        run_process(&ffmpeg_path(), &["-version".to_string()])
            .map(|out| out.status.success())
            .unwrap_or(false)
    }

    /// Six seconds, 60 fps, keyframes every 2 s (0/2/4) and 5.1 sound.
    fn sample_clip(dir: &Path) -> PathBuf {
        let out = dir.join("clip.mp4");
        let args = [
            "-y",
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=640x360:rate=60:duration=6",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:sample_rate=48000:duration=6",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-g",
            "120",
            "-c:a",
            "aac",
            "-ac",
            "6",
        ]
        .iter()
        .map(|s| s.to_string())
        .chain([out.to_string_lossy().into_owned()])
        .collect::<Vec<String>>();
        let output = run_process(&ffmpeg_path(), &args).expect("build sample");
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        out
    }

    fn cut(input: &Path, out: &Path, start: f64, end: f64, target_mb: f64) {
        let mut progress = |_: &ProgressUpdate| {};
        encode_video_with_game(
            &input.to_string_lossy(),
            &out.to_string_lossy(),
            start,
            end,
            target_mb,
            "cpu_balanced",
            Some(VideoCodec::H264),
            "balanced",
            Some(false),
            None,
            None,
            None,
            None,
            &mut progress,
            &CancellationToken::new(),
        )
        .expect("export");
    }

    #[test]
    fn a_cut_between_keyframes_is_re_encoded_to_the_requested_seconds() {
        if !ffmpeg_ready() {
            eprintln!("ffmpeg missing, skipping export test");
            return;
        }
        let dir = scratch("misaligned");
        let input = sample_clip(&dir);
        let out = dir.join("cut.mp4");
        // 2.5 s is half a GOP away from the keyframe at 2.0, so a stream copy
        // used to start 0.5 s early and end 0.5 s short.
        cut(&input, &out, 2.5, 4.5, 5.0);

        let (start, duration) = crate::media::content_span(&out.to_string_lossy()).expect("span");
        assert!(start.abs() < 0.06, "starts at {start:.3} s");
        assert!(
            (duration - 2.0).abs() < 0.15,
            "runs {duration:.3} s instead of 2.0"
        );
        let info = crate::media::probe_video_strict(&out.to_string_lossy()).expect("probe");
        assert_eq!(info.audio_channels, 2, "5.1 sources are downmixed");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_cut_on_a_keyframe_stays_a_stream_copy() {
        if !ffmpeg_ready() {
            eprintln!("ffmpeg missing, skipping export test");
            return;
        }
        let dir = scratch("aligned");
        let input = sample_clip(&dir);
        let out = dir.join("cut.mp4");
        cut(&input, &out, 4.0, 6.0, 5.0);

        let source = crate::media::probe_video_strict(&input.to_string_lossy()).expect("source");
        let copied = crate::media::probe_video_strict(&out.to_string_lossy()).expect("copy");
        // A copy keeps the source bitrate; a re-encode would be resized to fit
        // the multi-megabit budget the plan asks for.
        let ratio = copied.bitrate as f64 / source.bitrate.max(1) as f64;
        assert!(
            (0.9..1.1).contains(&ratio),
            "bitrate {ratio:.2}× the source: not a copy"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_stream_copy_still_hands_over_stereo_audio() {
        if !ffmpeg_ready() {
            eprintln!("ffmpeg missing, skipping export test");
            return;
        }
        let dir = scratch("copy-stereo");
        let input = sample_clip(&dir);
        let out = dir.join("cut.mp4");
        cut(&input, &out, 4.0, 6.0, 5.0);

        let source = crate::media::probe_video_strict(&input.to_string_lossy()).expect("source");
        assert_eq!(source.audio_channels, 6, "the fixture is 5.1");
        let copied = crate::media::probe_video_strict(&out.to_string_lossy()).expect("copy");
        // The video is copied, but a 5.1 track must not survive a remux: some
        // platforms reject it and the plan budgeted for stereo.
        assert_eq!(copied.audio_channels, 2);
        let ratio = copied.bitrate as f64 / source.bitrate.max(1) as f64;
        assert!((0.9..1.1).contains(&ratio), "video was not copied");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_huge_limit_on_a_short_clip_still_exports() {
        if !ffmpeg_ready() {
            eprintln!("ffmpeg missing, skipping export test");
            return;
        }
        let dir = scratch("huge-limit");
        let input = sample_clip(&dir);
        let out = dir.join("cut.mp4");
        // A "500 MB" preset on a few seconds of video must not ask the encoder
        // for a bitrate it cannot open.
        cut(&input, &out, 0.0, 5.0, 500.0);
        let size = std::fs::metadata(&out).expect("output").len();
        assert!(size > 10_000 && size < 500_000_000, "{size} bytes");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_export_never_exceeds_the_hard_limit() {
        if !ffmpeg_ready() {
            eprintln!("ffmpeg missing, skipping export test");
            return;
        }
        let dir = scratch("limit");
        let input = sample_clip(&dir);
        let out = dir.join("cut.mp4");
        cut(&input, &out, 0.0, 5.0, 0.5);

        let size = std::fs::metadata(&out).expect("output").len();
        assert!(size <= 500_000, "{size} bytes for a 0.5 MB limit");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mixed_and_separate_multitrack_exports_keep_their_layout() {
        if !ffmpeg_ready() {
            eprintln!("ffmpeg missing, skipping export test");
            return;
        }
        let dir = scratch("track-modes");
        let input = dir.join("multi.mp4");
        let fixture: Vec<String> = [
            "-y",
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=320x180:rate=24:duration=3",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:duration=3",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=220:sample_rate=48000:duration=3",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "aac",
        ]
        .iter()
        .map(|s| s.to_string())
        .chain([
            "-map".into(),
            "0:v:0".into(),
            "-map".into(),
            "1:a:0".into(),
            "-map".into(),
            "2:a:0".into(),
            input.to_string_lossy().into_owned(),
        ])
        .collect();
        let built = run_process(&ffmpeg_path(), &fixture).expect("build multitrack sample");
        assert!(
            built.status.success(),
            "{}",
            String::from_utf8_lossy(&built.stderr)
        );
        let source = crate::media::probe_video_strict(&input.to_string_lossy()).expect("probe");
        assert_eq!(source.audio_streams.len(), 2, "fixture carries two tracks");

        let mut progress = |_: &ProgressUpdate| {};
        let mut encode = |out: &Path, mode: AudioTrackMode, gains: Option<&[f32]>| {
            encode_video_with_game_mode(
                &input.to_string_lossy(),
                &out.to_string_lossy(),
                0.5,
                2.5,
                5.0,
                SizeUnit::Megabyte,
                "cpu_balanced",
                Some(VideoCodec::H264),
                "balanced",
                Some(false),
                None,
                None,
                Some(&[0, 1]),
                gains,
                mode,
                &mut progress,
                &CancellationToken::new(),
            )
            .expect("multitrack export")
        };

        let mixed_path = dir.join("mixed.mp4");
        encode(&mixed_path, AudioTrackMode::Mix, None);
        let mixed = crate::media::probe_video_strict(&mixed_path.to_string_lossy()).expect("probe");
        assert_eq!(mixed.audio_streams.len(), 1, "mix sums to one track");
        assert_eq!(mixed.audio_channels, 2, "mix is stereo");

        let separate_path = dir.join("separate.mp4");
        encode(&separate_path, AudioTrackMode::Separate, None);
        let separate =
            crate::media::probe_video_strict(&separate_path.to_string_lossy()).expect("probe");
        assert_eq!(
            separate.audio_streams.len(),
            2,
            "separate keeps both tracks"
        );

        // Per-track gains ride volume filters in both layouts; the
        // exports still succeed end to end.
        let gained_mix_path = dir.join("gained_mix.mp4");
        encode(&gained_mix_path, AudioTrackMode::Mix, Some(&[50.0, 150.0]));
        let gained_mix =
            crate::media::probe_video_strict(&gained_mix_path.to_string_lossy()).expect("probe");
        assert_eq!(
            gained_mix.audio_streams.len(),
            1,
            "gained mix sums to one track"
        );

        let gained_separate_path = dir.join("gained_separate.mp4");
        encode(
            &gained_separate_path,
            AudioTrackMode::Separate,
            Some(&[50.0, 150.0]),
        );
        let gained_separate =
            crate::media::probe_video_strict(&gained_separate_path.to_string_lossy())
                .expect("probe");
        assert_eq!(
            gained_separate.audio_streams.len(),
            2,
            "gained separate keeps both tracks"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn preset_parsing() {
        let (codec, speed, hw) = parse_preset_mode("CPU_HEVC_FAST");
        assert_eq!(codec, VideoCodec::Hevc);
        assert_eq!(speed, "fast");
        assert!(!hw);

        let (codec, _, hw) = parse_preset_mode("AV1_NVENC_HQ");
        assert_eq!(codec, VideoCodec::Av1);
        assert!(hw);
    }
}
