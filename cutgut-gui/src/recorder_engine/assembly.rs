//! Clip assembly for the recorder: sealing per-segment wall-clock
//! timings (`SegmentTiming`), mapping each picked segment to its own
//! audio window, rendering one AAC track per audio role, and writing
//! the `.cutgut.json` manifest.

use super::video_capture::process_name;
use super::*;

/// Seals wall-clock timings for every closed segment in `segments`
/// (all but the newest, still being written) from its file mtime —
/// the moment the segment muxer finished that segment. Segments keep
/// their first sealing; entries for segments that have left the ring
/// listing are pruned.
pub(super) fn record_segment_timings(shared: &Shared, segments: &[(u64, PathBuf)]) {
    if segments.len() < 2 {
        return;
    }
    let mut timings = shared.segment_timings.lock().unwrap();
    for (index, path) in &segments[..segments.len() - 1] {
        if timings.iter().any(|timing| timing.index == *index) {
            continue;
        }
        if let Ok(meta) = std::fs::metadata(path) {
            if let Ok(modified) = meta.modified() {
                timings.push(clipcap::SegmentTiming::from_end_us(
                    *index,
                    unix_micros(modified),
                ));
            }
        }
    }
    timings.sort_by_key(|timing| timing.index);
    let first = segments[0].0;
    timings.retain(|timing| timing.index >= first);
}

pub(super) fn assemble_clip(shared: Arc<Shared>) {
    // Track (role, label) pairs come from the audio manager registry:
    // it also remembers tracks that stopped recently, whose chunks are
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
    let ring_dir = Path::new(&config.ring_dir);
    let mut segments = clipcap::list_segment_files(ring_dir);
    // Let the segment containing the press moment finish writing (at most
    // ~0.5 s), so the clip really ends at the press instead of up to a
    // segment early. The newest file in the listing is always the
    // still-open one; wait until a newer index appears.
    if let Some(&(max_index, _)) = segments.last() {
        let deadline = std::time::Instant::now() + Duration::from_millis(750);
        while std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
            let current = clipcap::list_segment_files(ring_dir);
            if current.last().map(|(index, _)| *index).unwrap_or(0) > max_index {
                segments = current;
                break;
            }
        }
    }
    // A finished session's final segment may hold its flushed audio
    // backlog (tens of seconds queued while video was starved in
    // exclusive fullscreen); including it stretches the clip's audio
    // timeline past its video and desyncs everything after the splice.
    let session_starts = shared.session_starts.lock().unwrap().clone();
    let segments = clipcap::drop_session_final_segments(&segments, &session_starts);
    // Seal timings for segments closed since the last housekeeping pass
    // so every picked segment below has a wall-clock span to cut to.
    record_segment_timings(&shared, &segments);
    let mut picked = clipcap::select_clip_segments(&segments, config.effective_clip_seconds());
    if clipcap::is_av1_codec(&codec) {
        // Segments whose owning init segment never landed (session died
        // before writing it) would fail the whole assembly inside
        // ffmpeg; drop those groups and clip what remains instead.
        let inits = shared.ring_inits.lock().unwrap().clone();
        picked = clipcap::drop_segments_missing_inits(picked, &inits, |name| {
            ring_dir.join(name).is_file()
        });
    }
    if picked.is_empty() {
        warn("not enough buffered footage yet — let the buffer fill for a few seconds");
        return;
    }
    let seconds = ((picked.len() as u32) / clipcap::SEGMENTS_PER_SECOND).max(1);
    // The last closed segment's mtime is when its final frame was written,
    // i.e. the wall-clock end of the clip. It anchors the fallback
    // window instead of an arbitrary "now" sampled by the assembly thread.
    let end_us = picked
        .last()
        .and_then(|path| std::fs::metadata(path).ok())
        .and_then(|meta| meta.modified().ok())
        .map(unix_micros)
        .unwrap_or_else(unix_micros_now);
    let window_us = picked.len() as i64 * clipcap::SEGMENT_US;
    let start_us = end_us - window_us;
    // Audio is cut per picked segment against its sealed wall-clock
    // span: a restart gap inside the picked range (the capture session
    // died and respawned seconds later, so the segments cover more
    // wall time than their summed duration) is skipped instead of
    // shifting the sound ahead of the picture by the gap's length.
    // The contiguous window above remains the fallback anchor for any
    // segment whose timing never sealed.
    let picked_indices: Vec<u64> = picked
        .iter()
        .filter_map(|path| clipcap::segment_index(path))
        .collect();
    let windows = if picked_indices.len() == picked.len() {
        let timings = shared.segment_timings.lock().unwrap().clone();
        clipcap::segment_windows(&picked_indices, &timings, start_us)
    } else {
        (0..picked.len())
            .map(|i| {
                let start = start_us + i as i64 * clipcap::SEGMENT_US;
                (start, start + clipcap::SEGMENT_US)
            })
            .collect()
    };
    let gaps = windows
        .windows(2)
        .filter(|pair| pair[1].0 > pair[0].1)
        .count();
    let union_start_us = windows.first().map(|w| w.0).unwrap_or(start_us);
    let union_end_us = windows.last().map(|w| w.1).unwrap_or(end_us);
    let pcm_chunks = clipcap::list_pcm_chunks(ring_dir);

    let (fg_pid, fg_name) = foreground_label();
    let own_name = process_name(std::process::id()).unwrap_or_default();
    let own_stem = own_name
        .strip_suffix(".exe")
        .unwrap_or(&own_name)
        .to_string();
    let label_raw = if fg_pid == std::process::id()
        || fg_name.is_empty()
        || fg_name.eq_ignore_ascii_case(&own_stem)
    {
        start_label.clone()
    } else if fg_name.eq_ignore_ascii_case("explorer") {
        "Desktop".to_string()
    } else {
        fg_name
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
    let final_path = dir.join(format!("{label}_{stamp}_{seconds}s.mkv"));
    // Unique temp names: two presses within the same second must not race
    // on the same intermediate files.
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let part_path = dir.join(format!("{label}_{stamp}_{seconds}s-{unique}.mkv.part"));
    // Build the assembly input. H.264 ring: byte-concatenate the TS
    // segments into one temp stream — their timestamps are continuous by
    // construction, so the assembly remux is a plain stream copy with no
    // per-segment offset math (which is what used to stretch clips past
    // their length and judder every second). AV1 ring (TS cannot carry
    // AV1): generate a playlist over the picked fMP4 segments and let
    // the HLS demuxer walk their continuous timeline instead — still a
    // pure stream copy.
    let input_path = if clipcap::is_av1_codec(&codec) {
        let picked_idx: Vec<(u64, String)> = picked
            .iter()
            .filter_map(|path| {
                Some((
                    clipcap::segment_index(path)?,
                    path.file_name()?.to_string_lossy().into_owned(),
                ))
            })
            .collect();
        let inits = shared.ring_inits.lock().unwrap().clone();
        let playlist_path = ring_dir.join(format!("playlist-{}-{unique}.m3u8", std::process::id()));
        let text = clipcap::hls_playlist_text(&picked_idx, &inits);
        if let Err(error) = std::fs::write(&playlist_path, text) {
            fail(format!("write playlist: {error}"));
            return;
        }
        playlist_path
    } else {
        let concat_path = ring_dir.join(format!("concat-{}-{unique}.ts", std::process::id()));
        let concat_result = (|| -> std::io::Result<()> {
            let mut out_file = std::fs::File::create(&concat_path)?;
            for segment in &picked {
                let mut in_file = std::fs::File::open(segment)?;
                std::io::copy(&mut in_file, &mut out_file)?;
            }
            Ok(())
        })();
        if let Err(error) = concat_result {
            let _ = std::fs::remove_file(&concat_path);
            fail(format!("concat segments: {error}"));
            return;
        }
        concat_path
    };
    // Render each role's PCM chunks onto the picked segments' wall-clock
    // windows, concatenated in segment order. Raw tracks are always
    // s16le; ffmpeg turns them into AAC while the video itself is
    // stream-copied.
    let mut raw_tracks: Vec<RawAudioTrack> = Vec::new();
    let mut rendered_roles: Vec<(String, String)> = Vec::new();
    let mut render_error: Option<String> = None;
    for (role, track_label) in &tracks {
        let chunks = clipcap::pcm_track_chunks(&pcm_chunks, role, union_start_us, union_end_us);
        let Some(first) = chunks.first() else {
            continue;
        };
        let sample_rate = first.sample_rate;
        let channels = first.channels;
        let index = raw_tracks.len();
        let path = ring_dir.join(format!("track-{index}-{role}-{unique}.raw"));
        let rendered = std::fs::File::create(&path)
            .map_err(|error| error.to_string())
            .and_then(|mut file| {
                clipcap::render_pcm_track_windows(
                    &chunks,
                    &windows,
                    sample_rate,
                    channels,
                    &mut file,
                )
                .map_err(|error| error.to_string())
            });
        if let Err(error) = rendered {
            render_error = Some(format!("render audio {role}: {error}"));
            let _ = std::fs::remove_file(&path);
            break;
        }
        raw_tracks.push(RawAudioTrack {
            path,
            sample_rate,
            channels,
            title: track_label.clone(),
        });
        rendered_roles.push((role.clone(), track_label.clone()));
    }
    if let Some(error) = render_error {
        for track in &raw_tracks {
            let _ = std::fs::remove_file(&track.path);
        }
        let _ = std::fs::remove_file(&input_path);
        fail(error);
        return;
    }
    let args = clipcap::clip_assemble_args(&input_path, &part_path, &label, &raw_tracks);
    engine_log(&format!(
        "clip window {start_us}..{end_us} us ({} audio track(s), {gaps} restart gap(s) skipped); {}",
        raw_tracks.len(),
        args.join(" ")
    ));
    let output = cutgut::ffmpeg::command(&config.ffmpeg_path)
        .args(&args)
        .output();
    let _ = std::fs::remove_file(&input_path);
    for track in &raw_tracks {
        let _ = std::fs::remove_file(&track.path);
    }
    match output {
        Ok(out) if out.status.success() && part_path.is_file() => {
            if let Err(error) = std::fs::rename(&part_path, &final_path) {
                fail(format!("finalize clip: {error}"));
                let _ = std::fs::remove_file(&part_path);
                return;
            }
            let ended = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            let manifest = ClipManifest {
                label: label.clone(),
                source_kind: source_kind.to_string(),
                monitor_idx: current_monitor,
                width: 0,
                height: 0,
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
                let _ = std::fs::write(&manifest_path, text);
            }
            emit(serde_json::json!({
                "event": "clip_ready",
                "path": final_path.to_string_lossy(),
                "seconds": seconds,
            }));
        }
        Ok(out) => {
            let _ = std::fs::remove_file(&part_path);
            fail(format!(
                "clip assembly failed: {}",
                String::from_utf8_lossy(&out.stderr)
                    .lines()
                    .last()
                    .unwrap_or_default()
            ));
        }
        Err(error) => {
            let _ = std::fs::remove_file(&part_path);
            fail(format!("clip assembly: {error}"));
        }
    }
}
