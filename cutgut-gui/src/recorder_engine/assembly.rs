//! Clip assembly for the recorder: picking sealed bundles out of the
//! in-RAM replay buffer, cutting each audio track per bundle against
//! its sealed wall-clock span (`segment_windows`), and writing the
//! `.cutgut.json` manifest. The picked bundles and rendered audio are
//! materialised into temp files under the ring dir only for the final
//! mux, then deleted — recording itself stays disk-free.

use super::video_capture::process_name;
use super::*;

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
    // A finished session's final bundle may hold its flushed audio
    // backlog (tens of seconds queued while video was starved in
    // exclusive fullscreen); including it stretches the clip's audio
    // timeline past its video and desyncs everything after the splice.
    let session_starts = shared.session_starts.lock().unwrap().clone();
    let available: Vec<u64> = bundles.iter().map(|bundle| bundle.index).collect();
    let available = clipcap::drop_session_final_indices(&available, &session_starts);
    let picked_set = clipcap::select_clip_indices(&available, config.effective_clip_seconds());
    let av1 = clipcap::is_av1_codec(&codec);
    let mut picked: Vec<VideoBundle> = bundles
        .into_iter()
        .filter(|bundle| picked_set.contains(&bundle.index))
        .collect();
    if av1 {
        // Bundles whose session header never arrived (the session died
        // mid-init) cannot be rebuilt into standalone segment files;
        // drop those groups and clip what remains instead.
        picked.retain(|bundle| bundle.header.is_some());
    }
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
    // Scratch dir for the files the mux needs: materialised from RAM
    // only now, deleted wholesale right after the mux.
    let temp_dir =
        Path::new(&config.ring_dir).join(format!("assemble-{}-{unique}", std::process::id()));
    if let Err(error) = std::fs::create_dir_all(&temp_dir) {
        fail(format!("assembly temp dir: {error}"));
        return;
    }
    let cleanup_temp = |dir: &Path| {
        let _ = std::fs::remove_dir_all(dir);
    };
    // Build the assembly input. H.264 buffer: write the picked TS
    // bundles back-to-back into one temp stream — their timestamps are
    // continuous by construction, so the assembly remux is a plain
    // stream copy with no per-bundle offset math (which is what used
    // to stretch clips past their length and judder every second).
    // AV1 buffer (TS cannot carry AV1): rebuild each bundle as a
    // standalone fMP4 segment file (session header + fragment), write
    // the per-session init files, and generate a playlist over them so
    // the HLS demuxer walks their continuous timeline — still a pure
    // stream copy.
    let input_result: Result<PathBuf, String> = (|| {
        if av1 {
            let mut inits: Vec<(u64, String)> = Vec::new();
            for bundle in &picked {
                let header = bundle.header.as_deref().ok_or("missing session header")?;
                let seg_name = format!("seg{:06}.mp4", bundle.index);
                let mut file = std::fs::File::create(temp_dir.join(&seg_name))
                    .map_err(|error| error.to_string())?;
                file.write_all(header).map_err(|error| error.to_string())?;
                file.write_all(&bundle.data)
                    .map_err(|error| error.to_string())?;
                if !inits
                    .iter()
                    .any(|(start, _)| *start == bundle.session_start)
                {
                    let init_name = format!("init-{}.mp4", bundle.session_start);
                    std::fs::write(temp_dir.join(&init_name), header)
                        .map_err(|error| error.to_string())?;
                    inits.push((bundle.session_start, init_name));
                }
            }
            let picked_pairs: Vec<(u64, String)> = picked
                .iter()
                .map(|bundle| (bundle.index, format!("seg{:06}.mp4", bundle.index)))
                .collect();
            let playlist_path =
                temp_dir.join(format!("playlist-{}-{unique}.m3u8", std::process::id()));
            std::fs::write(
                &playlist_path,
                clipcap::hls_playlist_text(&picked_pairs, &inits),
            )
            .map_err(|error| error.to_string())?;
            Ok(playlist_path)
        } else {
            let concat_path = temp_dir.join(format!("concat-{}-{unique}.ts", std::process::id()));
            let mut file = std::fs::File::create(&concat_path).map_err(|e| e.to_string())?;
            for bundle in &picked {
                file.write_all(&bundle.data)
                    .map_err(|error| error.to_string())?;
            }
            Ok(concat_path)
        }
    })();
    let input_path = match input_result {
        Ok(path) => path,
        Err(error) => {
            cleanup_temp(&temp_dir);
            fail(format!("materialise clip input: {error}"));
            return;
        }
    };
    // Render each role's in-RAM blocks onto the picked bundles'
    // wall-clock windows, concatenated in bundle order. Raw tracks are
    // always s16le; ffmpeg turns them into AAC while the video itself
    // is stream-copied.
    let mut raw_tracks: Vec<RawAudioTrack> = Vec::new();
    let mut rendered_roles: Vec<(String, String)> = Vec::new();
    let mut render_error: Option<String> = None;
    for (role, track_label) in &tracks {
        let all_blocks = shared.audio.lock().unwrap().blocks_snapshot(role);
        let blocks = clipcap::pcm_track_blocks(&all_blocks, union_start_us, union_end_us);
        let Some(first) = blocks.first() else {
            continue;
        };
        let sample_rate = first.sample_rate;
        let channels = first.channels;
        let index = raw_tracks.len();
        let path = temp_dir.join(format!("track-{index}-{role}-{unique}.raw"));
        let rendered = std::fs::File::create(&path)
            .map_err(|error| error.to_string())
            .and_then(|mut file| {
                clipcap::render_pcm_blocks_windows(
                    &blocks,
                    &windows,
                    sample_rate,
                    channels,
                    &mut file,
                )
                .map_err(|error| error.to_string())
            });
        if let Err(error) = rendered {
            render_error = Some(format!("render audio {role}: {error}"));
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
        cleanup_temp(&temp_dir);
        fail(error);
        return;
    }
    let args = clipcap::clip_assemble_args(&input_path, &part_path, &label, &raw_tracks);
    engine_log(&format!(
        "clip window {union_start_us}..{union_end_us} us ({} audio track(s), {gaps} restart gap(s) skipped); {}",
        raw_tracks.len(),
        args.join(" ")
    ));
    let output = cutgut::ffmpeg::command(&config.ffmpeg_path)
        .args(&args)
        .output();
    cleanup_temp(&temp_dir);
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
