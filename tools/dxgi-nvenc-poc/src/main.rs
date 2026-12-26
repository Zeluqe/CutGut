mod capture;
mod ffmpeg;
mod repeat;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use capture::{Capture, PollResult};
use ffmpeg::{FFmpeg, Frame, Muxer, PacketLog};
use repeat::{RepeatCause, RepeatDiagnostics, RepeatSummary};
use serde::Serialize;
use serde_json::Value;
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput,
    VIRTUAL_KEY, VK_MENU, VK_TAB,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, GetWindowTextW, SetForegroundWindow,
};

const RECOVERY_BACKOFF_MS: [u64; 4] = [50, 100, 200, 500];
// There is deliberately no staging texture and no call to ID3D11DeviceContext::Map.
const MAP_READ_CALLS: u32 = 0;

struct ComGuard;

impl ComGuard {
    fn init() -> Result<Self, String> {
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
            .ok()
            .map_err(|error| format!("CoInitializeEx(MTA): {error}"))?;
        Ok(Self)
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

#[derive(Debug)]
struct Config {
    probe_only: bool,
    output: PathBuf,
    output_idx: u32,
    width: u32,
    height: u32,
    fps: u32,
    frames: u64,
    alt_tab_at: Option<u64>,
    inject_access_lost_at: Option<u64>,
}

impl Config {
    fn parse() -> Result<Self, String> {
        let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let mut duration_secs = 60u64;
        let mut frames_override = None;
        let mut config = Self {
            probe_only: false,
            output: manifest.join("out/dxgi-nvenc-poc.nut"),
            output_idx: 0,
            width: 1920,
            height: 1080,
            fps: 60,
            frames: 0,
            alt_tab_at: None,
            inject_access_lost_at: None,
        };
        let mut args = std::env::args().skip(1);
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--probe" => config.probe_only = true,
                "--no-alt-tab" => config.alt_tab_at = None,
                "--no-inject-access-lost" => config.inject_access_lost_at = None,
                "--output" => config.output = PathBuf::from(next_value(&mut args, "--output")?),
                "--output-idx" => config.output_idx = parse_value(&mut args, "--output-idx")?,
                "--width" => config.width = parse_value(&mut args, "--width")?,
                "--height" => config.height = parse_value(&mut args, "--height")?,
                "--fps" => config.fps = parse_value(&mut args, "--fps")?,
                "--duration-secs" => duration_secs = parse_value(&mut args, "--duration-secs")?,
                "--frames" => frames_override = Some(parse_value(&mut args, "--frames")?),
                "--alt-tab-at" => config.alt_tab_at = Some(parse_value(&mut args, "--alt-tab-at")?),
                "--inject-access-lost-at" => {
                    config.inject_access_lost_at =
                        Some(parse_value(&mut args, "--inject-access-lost-at")?)
                }
                other => return Err(format!("unknown argument {other}")),
            }
        }
        let duration_frames = duration_secs
            .checked_mul(u64::from(config.fps))
            .ok_or_else(|| "duration-secs * fps overflows the frame counter".to_string())?;
        config.frames = frames_override.unwrap_or(duration_frames);
        if config.width == 0
            || config.height == 0
            || config.width % 2 != 0
            || config.height % 2 != 0
        {
            return Err("width and height must be nonzero even numbers".into());
        }
        if config.fps == 0 || config.frames == 0 {
            return Err("fps and the duration/frame count must be positive".into());
        }
        Ok(config)
    }
}

fn next_value(args: &mut impl Iterator<Item = String>, flag: &str) -> Result<String, String> {
    args.next()
        .ok_or_else(|| format!("{flag} requires a value"))
}

fn parse_value<T: std::str::FromStr>(
    args: &mut impl Iterator<Item = String>,
    flag: &str,
) -> Result<T, String> {
    let value = next_value(args, flag)?;
    value
        .parse::<T>()
        .map_err(|_| format!("invalid value for {flag}: {value}"))
}

fn qpc_now() -> i64 {
    let mut value = 0;
    let _ = unsafe { QueryPerformanceCounter(&mut value) };
    value
}

fn qpc_frequency() -> i64 {
    let mut value = 0;
    let _ = unsafe { QueryPerformanceFrequency(&mut value) };
    value.max(1)
}

fn frame_deadline(start: i64, frame_index: u64, frequency: i64, fps: u32) -> i64 {
    (start as i128 + (frame_index as i128 * frequency as i128 / fps.max(1) as i128))
        .clamp(i64::MIN as i128, i64::MAX as i128) as i64
}

struct AltTabTest {
    at: Option<u64>,
    restore_delay: u64,
    previous: HWND,
    sent: bool,
    restored: Option<bool>,
    before: String,
    after: String,
}

impl AltTabTest {
    fn new(at: Option<u64>, fps: u32) -> Self {
        Self {
            at,
            restore_delay: (fps / 2).max(1) as u64,
            previous: HWND(std::ptr::null_mut()),
            sent: false,
            restored: None,
            before: String::new(),
            after: String::new(),
        }
    }

    fn update(&mut self, frame_index: u64) -> Result<(), String> {
        let Some(at) = self.at else { return Ok(()) };
        if frame_index == at {
            self.previous = unsafe { GetForegroundWindow() };
            self.before = window_title(self.previous);
            let inputs = [
                key_input(VK_MENU, KEYBD_EVENT_FLAGS(0)),
                key_input(VK_TAB, KEYBD_EVENT_FLAGS(0)),
                key_input(VK_TAB, KEYEVENTF_KEYUP),
                key_input(VK_MENU, KEYEVENTF_KEYUP),
            ];
            let sent = unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) };
            if sent != inputs.len() as u32 {
                return Err(format!(
                    "SendInput(Alt-Tab) sent {sent}/{} events",
                    inputs.len()
                ));
            }
            self.sent = true;
            self.after = window_title(unsafe { GetForegroundWindow() });
            println!(
                "ALTTAB sent=1 frame={frame_index} before={} after={}",
                self.before, self.after
            );
        }
        if self.sent && self.restored.is_none() && frame_index >= at + self.restore_delay {
            let success = unsafe { SetForegroundWindow(self.previous) }.as_bool();
            self.restored = Some(success);
            println!("ALTTAB restore_foreground={success}");
        }
        Ok(())
    }
}

fn key_input(vk: VIRTUAL_KEY, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn window_title(hwnd: HWND) -> String {
    if hwnd.0.is_null() {
        return "<none>".into();
    }
    let mut text = [0u16; 512];
    let count = unsafe { GetWindowTextW(hwnd, &mut text) };
    if count <= 0 {
        return format!("HWND({:p})", hwnd.0);
    }
    String::from_utf16_lossy(&text[..count as usize])
}

#[derive(Debug, Serialize)]
struct Summary {
    map_read_calls: u32,
    encoded_packets: usize,
    new_frames: u64,
    repeated_frames: u64,
    native_access_lost: u64,
    injected_access_lost: u64,
    duplication_recoveries: u64,
    alt_tab_sent: bool,
    alt_tab_native_access_lost: u64,
    qpc_start: i64,
    qpc_frequency: i64,
    qpc_pts_monotonic: bool,
    qpc_dts_monotonic: bool,
    ffprobe_matches_qpc_timeline: bool,
    #[serde(flatten)]
    repeat_reasons: RepeatSummary,
}

fn main() {
    match run() {
        Ok(()) => println!("POC PASS"),
        Err(error) => {
            eprintln!("POC FAILED: {error}");
            std::process::exit(1);
        }
    }
}

fn run() -> Result<(), String> {
    let config = Config::parse()?;
    let sdk = std::env::var_os("FFMPEG_SDK")
        .map(PathBuf::from)
        .ok_or_else(|| {
            "set FFMPEG_SDK locally to the shared FFmpeg 9.1 SDK directory".to_string()
        })?;
    let _com = ComGuard::init()?;
    let frequency = qpc_frequency();
    let start = qpc_now();
    let mut capture = Capture::new(config.output_idx, config.width, config.height, config.fps)?;
    let mut ffmpeg = FFmpeg::new(
        &capture.device,
        &capture.context,
        config.width,
        config.height,
        config.fps,
        start,
        frequency,
    )?;
    println!("PREFLIGHT PASS");
    if config.probe_only {
        return Ok(());
    }
    if let Some(parent) = config.output.parent() {
        fs::create_dir_all(parent).map_err(|error| format!("create output directory: {error}"))?;
    }
    let mut muxer = Muxer::new(&ffmpeg, &config.output, start, frequency)?;
    let mut alt_tab = AltTabTest::new(config.alt_tab_at, config.fps);
    let mut last_valid: Option<Frame> = None;
    let mut new_frames = 0u64;
    let mut repeated_frames = 0u64;
    let mut native_access_lost = 0u64;
    let mut injected_access_lost = 0u64;
    let mut recoveries = 0u64;
    let mut recovery_index = 0usize;
    let mut next_recovery_qpc = 0i64;
    let mut repeat_diagnostics = RepeatDiagnostics::new(start);

    println!(
        "CAPTURE_START frames={} fps={} map_read_calls=0",
        config.frames, config.fps
    );
    for frame_index in 0..config.frames {
        let deadline = frame_deadline(start, frame_index, frequency, config.fps);
        while qpc_now() < deadline {
            std::thread::sleep(
                Duration::from_millis(1).min(Duration::from_nanos(
                    ((deadline - qpc_now()).max(1) as u128 * 1_000_000_000u128 / frequency as u128)
                        .clamp(1, 1_000_000) as u64,
                )),
            );
        }
        alt_tab.update(frame_index)?;

        if config.inject_access_lost_at == Some(frame_index)
            && native_access_lost == 0
            && injected_access_lost == 0
        {
            capture.drop_duplication();
            injected_access_lost += 1;
            recovery_index = 0;
            next_recovery_qpc = qpc_now() + frequency * 50 / 1000;
            println!("ACCESS_LOST_INJECTED frame={frame_index} source=explicit_test_seam");
        }
        let was_recovering = !capture.has_duplication();
        if !capture.has_duplication() && qpc_now() >= next_recovery_qpc && last_valid.is_some() {
            match capture.recover() {
                Ok(()) => {
                    recoveries += 1;
                    recovery_index = 0;
                    println!("DUP_RECOVERED count={recoveries} device_and_qpc_preserved=true");
                }
                Err(error) => {
                    recovery_index = (recovery_index + 1).min(RECOVERY_BACKOFF_MS.len() - 1);
                    next_recovery_qpc =
                        qpc_now() + frequency * RECOVERY_BACKOFF_MS[recovery_index] as i64 / 1000;
                    println!(
                        "DUP_RECOVERY_PENDING error={error} retry_ms={}",
                        RECOVERY_BACKOFF_MS[recovery_index]
                    );
                }
            }
        }

        let mut repeat_cause = None;
        let mut output = if capture.has_duplication() {
            match capture.poll(&ffmpeg) {
                PollResult::NewFrame(frame) => {
                    last_valid = Some(frame.clone_ref()?);
                    new_frames += 1;
                    Some(frame)
                }
                PollResult::NoFrame => {
                    repeat_cause = Some(RepeatCause::WaitTimeout);
                    None
                }
                PollResult::UnchangedDesktop => {
                    repeat_cause = Some(RepeatCause::UnchangedDesktop);
                    None
                }
                PollResult::AccessLost => {
                    native_access_lost += 1;
                    capture.drop_duplication();
                    recovery_index = 0;
                    next_recovery_qpc =
                        qpc_now() + frequency * RECOVERY_BACKOFF_MS[0] as i64 / 1000;
                    println!("ACCESS_LOST_NATIVE count={native_access_lost} frame={frame_index}");
                    repeat_cause = Some(RepeatCause::RecoveryReplay);
                    None
                }
                PollResult::Fatal(error) => return Err(error),
            }
        } else {
            None
        };
        if output.is_none() {
            if let Some(last) = last_valid.as_ref() {
                output = Some(last.clone_ref()?);
                repeated_frames += 1;
                if was_recovering && repeat_cause.is_none() {
                    repeat_cause = Some(RepeatCause::RecoveryReplay);
                }
            }
        }
        if let Some(frame) = output {
            ffmpeg.encode(&mut muxer, frame, deadline)?;
        }
        repeat_diagnostics.finish_iteration(
            qpc_now(),
            was_recovering || !capture.has_duplication(),
            repeat_cause,
        );
    }
    ffmpeg.finish(&mut muxer)?;
    let packets = muxer.packets().to_vec();
    let output_time_base = muxer.time_base();
    drop(last_valid);
    drop(muxer);
    drop(ffmpeg);
    drop(capture);

    let packet_log_path = config.output.with_extension("packets.json");
    fs::write(
        &packet_log_path,
        serde_json::to_vec_pretty(&packets).map_err(|e| e.to_string())?,
    )
    .map_err(|error| format!("write {}: {error}", packet_log_path.display()))?;
    let probe_result = verify_with_ffprobe(
        &sdk,
        &config.output,
        &packets,
        start,
        frequency,
        output_time_base,
    )?;
    let repeat_reasons = repeat_diagnostics.finish(frequency);
    let summary = Summary {
        map_read_calls: MAP_READ_CALLS,
        encoded_packets: packets.len(),
        new_frames,
        repeated_frames,
        native_access_lost,
        injected_access_lost,
        duplication_recoveries: recoveries,
        alt_tab_sent: alt_tab.sent,
        alt_tab_native_access_lost: native_access_lost,
        qpc_start: start,
        qpc_frequency: frequency,
        qpc_pts_monotonic: probe_result,
        qpc_dts_monotonic: probe_result,
        ffprobe_matches_qpc_timeline: probe_result,
        repeat_reasons: repeat_reasons.clone(),
    };
    let summary_path = config.output.with_extension("summary.json");
    fs::write(
        &summary_path,
        serde_json::to_vec_pretty(&summary).map_err(|e| e.to_string())?,
    )
    .map_err(|error| format!("write {}: {error}", summary_path.display()))?;
    println!("MAP_READ_CALLS=0 (no Map/D3D11_MAP_READ call exists in this PoC)");
    println!("QPC_TIMESTAMPS_MONOTONIC={probe_result}");
    println!(
        "RECOVERY native_access_lost={native_access_lost} injected_access_lost={injected_access_lost} recoveries={recoveries}"
    );
    println!(
        "OUTPUT file={} packets={} new_frames={new_frames} repeated_frames={repeated_frames}",
        config.output.display(),
        packets.len()
    );
    repeat_reasons.print();
    if !probe_result {
        return Err("ffprobe did not match the QPC packet timeline".into());
    }
    if (config.inject_access_lost_at.is_some() || native_access_lost > 0) && recoveries == 0 {
        return Err("ACCESS_LOST occurred without a successful duplication recovery".into());
    }
    if config.alt_tab_at.is_some() && !alt_tab.sent {
        return Err("requested Alt-Tab was not delivered".into());
    }
    Ok(())
}

fn json_i64(value: Option<&Value>, field: &str) -> Result<i64, String> {
    match value {
        Some(Value::String(text)) => text
            .parse::<i64>()
            .map_err(|_| format!("invalid {field}: {text}")),
        Some(Value::Number(number)) => number.as_i64().ok_or_else(|| format!("invalid {field}")),
        _ => Err(format!("missing {field}")),
    }
}

fn verify_with_ffprobe(
    sdk: &Path,
    output: &Path,
    expected: &[PacketLog],
    qpc_start: i64,
    qpc_frequency: i64,
    output_time_base: ffmpeg_sys_next::AVRational,
) -> Result<bool, String> {
    let process = Command::new(sdk.join("bin/ffprobe.exe"))
        .arg("-v")
        .arg("error")
        .arg("-select_streams")
        .arg("v:0")
        .arg("-show_entries")
        .arg("frame=best_effort_timestamp,pkt_dts:format_tags")
        .arg("-of")
        .arg("json")
        .arg(output)
        .output()
        .map_err(|error| format!("spawn ffprobe: {error}"))?;
    if !process.status.success() {
        return Err(format!(
            "ffprobe failed: {}",
            String::from_utf8_lossy(&process.stderr)
        ));
    }
    let value: Value = serde_json::from_slice(&process.stdout)
        .map_err(|error| format!("parse ffprobe JSON: {error}"))?;
    let frames = value
        .get("frames")
        .and_then(Value::as_array)
        .ok_or_else(|| "ffprobe returned no frames".to_string())?;
    if frames.len() != expected.len() {
        return Err(format!(
            "ffprobe frame count {} != encoded {}",
            frames.len(),
            expected.len()
        ));
    }
    let mut previous_pts = None;
    let mut previous_dts = None;
    for (index, (frame, packet)) in frames.iter().zip(expected).enumerate() {
        let pts = json_i64(frame.get("best_effort_timestamp"), "best_effort_timestamp")?;
        let dts = json_i64(frame.get("pkt_dts"), "pkt_dts")?;
        if pts != packet.pts || dts != packet.dts {
            return Err(format!(
                "ffprobe packet {index} pts/dts {pts}/{dts} != logged {}/{}",
                packet.pts, packet.dts
            ));
        }
        let expected_pts = crate::ffmpeg::qpc_rescale(
            (packet.qpc_tick - qpc_start).clamp(i64::MIN, i64::MAX),
            qpc_frequency,
            output_time_base,
        );
        if expected_pts != packet.pts {
            return Err(format!(
                "QPC mapping at frame {index}: expected pts {expected_pts}, got {}",
                packet.pts
            ));
        }
        if previous_pts.is_some_and(|previous| pts <= previous)
            || previous_dts.is_some_and(|previous| dts < previous)
        {
            return Err(format!("non-monotonic ffprobe timestamps at frame {index}"));
        }
        previous_pts = Some(pts);
        previous_dts = Some(dts);
    }
    let tags = value.get("format").and_then(|v| v.get("tags"));
    let start_tag = tags
        .and_then(|v| v.get("cutgut_poc_qpc_start"))
        .and_then(Value::as_str);
    let frequency_tag = tags
        .and_then(|v| v.get("cutgut_poc_qpc_frequency"))
        .and_then(Value::as_str);
    if start_tag.and_then(|text| text.parse::<i64>().ok()) != Some(qpc_start)
        || frequency_tag.and_then(|text| text.parse::<i64>().ok()) != Some(qpc_frequency)
    {
        return Err(format!(
            "NUT QPC metadata mismatch: start={start_tag:?} frequency={frequency_tag:?}"
        ));
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deadlines_remain_on_the_original_qpc_anchor() {
        assert_eq!(frame_deadline(1_000_000, 30, 10_000_000, 30), 11_000_000);
        assert_eq!(frame_deadline(1_000_000, 60, 10_000_000, 30), 21_000_000);
    }
}
