//! Gallery unit tests, extracted from `gallery/mod.rs`.
//! Declared as `#[cfg(test)] mod tests;` in the parent module.

use super::*;

fn stream(ordinal: u32, title: &str) -> AudioStreamInfo {
    AudioStreamInfo {
        ordinal,
        codec: "aac".into(),
        channels: 2,
        title: title.into(),
    }
}

#[test]
fn system_mix_defaults_off_when_app_tracks_exist() {
    // The full mix plus per-app tracks: the mix would double them.
    let streams = vec![
        stream(0, "System output"),
        stream(1, "Mic (MCHOSE V9 PRO)"),
        stream(2, "Discord"),
        stream(3, "chrome"),
    ];
    assert_eq!(
        default_track_selection(&streams),
        vec![false, true, true, true]
    );
    // System-only clip (system + microphone): the mix is the only
    // app sound, so it stays ticked.
    let system_only = vec![stream(0, "System output"), stream(1, "Microphone")];
    assert_eq!(default_track_selection(&system_only), vec![true, true]);
    // No system track at all: plain all-on.
    let apps_only = vec![stream(0, "chrome"), stream(1, "Microphone")];
    assert_eq!(default_track_selection(&apps_only), vec![true, true]);
}

#[test]
fn track_kinds_follow_the_stream_title() {
    assert_eq!(track_kind(&stream(0, "System output")), TrackKind::System);
    assert_eq!(
        track_kind(&stream(1, "Mic (MCHOSE V9 PRO)")),
        TrackKind::Microphone
    );
    assert_eq!(track_kind(&stream(2, "Microphone")), TrackKind::Microphone);
    assert_eq!(track_kind(&stream(3, "Discord")), TrackKind::Discord);
    assert_eq!(track_kind(&stream(4, "chrome")), TrackKind::Chrome);
    assert_eq!(track_kind(&stream(5, "Spotify")), TrackKind::Spotify);
    // Games resolve through the same name normalisation as the gallery
    // groups, so the embedded/Steam art keys line up.
    assert_eq!(
        track_kind(&stream(6, "Overwatch")),
        TrackKind::App("Overwatch 2".to_string())
    );
    assert_eq!(
        track_kind(&stream(7, "Minecraft")),
        TrackKind::App("Minecraft".to_string())
    );
    assert_eq!(track_kind(&stream(8, "")), TrackKind::Generic);
}

#[test]
fn doubling_selection_is_detected() {
    let streams = vec![
        stream(0, "System output"),
        stream(1, "Mic (MCHOSE V9 PRO)"),
        stream(2, "chrome"),
    ];
    // System mix + an app track = doubled app sound.
    assert!(selection_doubles_system(&streams, &[true, true, true]));
    assert!(selection_doubles_system(&streams, &[true, false, true]));
    // The defaults, and system+mic without apps, do not double.
    assert!(!selection_doubles_system(
        &streams,
        &default_track_selection(&streams)
    ));
    assert!(!selection_doubles_system(&streams, &[true, true, false]));
    assert!(!selection_doubles_system(&streams, &[false, true, true]));
    // Length mismatch never claims doubling.
    assert!(!selection_doubles_system(&streams, &[true]));
}

#[test]
fn overlapping_recording_folders_list_each_clip_once() {
    let root = tempfile::tempdir().unwrap();
    let child = root.path().join("Match");
    std::fs::create_dir(&child).unwrap();
    let session = child.join("Session");
    std::fs::create_dir(&session).unwrap();
    let clip = session.join("recording.mp4");
    std::fs::write(&clip, []).unwrap();

    scan_gallery(
        &[root.path().to_path_buf(), child],
        Path::new(""),
        &BTreeMap::new(),
        root.path(),
        &AtomicBool::new(false),
        |(groups, _), finished| {
            assert!(finished);
            assert_eq!(groups.len(), 1);
            // Windows groups a whole top-level folder under its own name;
            // elsewhere the clip is grouped by the folder that holds it, so a
            // nested library keeps its sessions apart. The second root must
            // not list the clip again on either platform.
            #[cfg(windows)]
            assert_eq!(groups[0].0, "Match");
            #[cfg(not(windows))]
            assert_eq!(groups[0].0, "Session");
            assert_eq!(groups[0].1.len(), 1);
            assert_eq!(groups[0].1[0].path, clip);
            true
        },
    );
}

#[test]
fn a_custom_game_override_moves_a_desktop_clip() {
    let path = PathBuf::from("C:/clips/desktop.mp4");
    let groups = vec![(
        "Desktop".to_owned(),
        vec![Clip {
            path: path.clone(),
            group: "Desktop".to_owned(),
            size: 1,
            mtime: 1,
        }],
    )];
    let mut overrides = BTreeMap::new();
    overrides.insert(path, "Necesse".to_owned());
    let groups = apply_game_overrides(groups, &overrides);
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].0, "Necesse");
    assert_eq!(groups[0].1[0].group, "Necesse");
}

#[test]
fn clip_navigation_follows_the_filtered_gallery_order() {
    let mut gallery = Gallery::new(Vec::new(), egui::Context::default());
    let clip = |path: &str, mtime: u64| Clip {
        path: PathBuf::from(path),
        group: "Game".into(),
        size: 0,
        mtime,
    };
    gallery.groups.push((
        "Game".into(),
        vec![clip("one.mp4", 1), clip("two.mp4", 2), clip("three.mp4", 3)],
    ));
    gallery
        .groups
        .push(("Other".into(), vec![clip("four.mp4", 4)]));
    // Oldest first, so the pushed order is also the displayed order.
    gallery.set_sort(0, false);
    let selected = Path::new("three.mp4");
    let (previous, next) = gallery.neighbors(selected, Lang::En);
    assert_eq!(previous.unwrap().path, Path::new("two.mp4"));
    assert_eq!(next.unwrap().path, Path::new("four.mp4"));
    gallery.filter = Filter::Favorites;
    gallery.library.favorites = [PathBuf::from("one.mp4"), selected.to_owned()].into();
    let (previous, next) = gallery.neighbors(selected, Lang::En);
    assert_eq!(previous.unwrap().path, Path::new("one.mp4"));
    assert!(next.is_none());
}

#[test]
fn recorder_clip_names_sort_newest_first_across_groups() {
    let mut gallery = Gallery::new(Vec::new(), egui::Context::default());
    let clip = |path: &str, group: &str| Clip {
        path: PathBuf::from(path),
        group: group.into(),
        size: 0,
        mtime: 0,
    };
    gallery.groups.push((
        "Desktop".into(),
        vec![clip(
            "/clips/Desktop/Desktop_20261216-220537_62s.mkv",
            "Desktop",
        )],
    ));
    gallery.groups.push((
        "Necesse".into(),
        vec![clip(
            "/clips/Necesse/Necesse_20261216-221000_30s.mkv",
            "Necesse",
        )],
    ));
    let names = |gallery: &Gallery| -> Vec<String> {
        gallery
            .sections(Lang::En)
            .into_iter()
            .flat_map(|section| section.clips)
            .map(|clip| clip.name())
            .collect()
    };
    let newest_first = vec![
        "Necesse_20261216-221000_30s.mkv".to_string(),
        "Desktop_20261216-220537_62s.mkv".to_string(),
    ];
    // The stamp in the file name wins over the scan order, so the newer
    // clip leads even though its group was scanned second.
    gallery.set_sort(0, true);
    assert_eq!(names(&gallery), newest_first);
    // The flat view is one sorted list, not group after group.
    gallery.group_by = GroupBy::None;
    assert_eq!(names(&gallery), newest_first);
}

#[test]
fn date_sort_splits_a_category_around_a_clip_from_another() {
    let mut gallery = Gallery::new(Vec::new(), egui::Context::default());
    let clip = |path: &str, group: &str| Clip {
        path: PathBuf::from(path),
        group: group.into(),
        size: 0,
        mtime: 0,
    };
    gallery.groups.push((
        "Counter-Strike 2".into(),
        vec![
            clip(
                "/clips/Counter-Strike 2/CS_20261216-220000_30s.mkv",
                "Counter-Strike 2",
            ),
            clip(
                "/clips/Counter-Strike 2/CS_20261216-230000_30s.mkv",
                "Counter-Strike 2",
            ),
        ],
    ));
    gallery.groups.push((
        "Fortnite".into(),
        vec![clip(
            "/clips/Fortnite/FN_20261216-221500_30s.mkv",
            "Fortnite",
        )],
    ));
    gallery.group_by = GroupBy::Game;
    gallery.set_sort(0, true);
    let layout: Vec<(String, Vec<String>)> = gallery
        .sections(Lang::En)
        .into_iter()
        .map(|section| {
            (
                section.name.to_string(),
                section.clips.iter().map(|clip| clip.name()).collect(),
            )
        })
        .collect();
    // Newest first across the whole gallery, and no section mixes two
    // categories: the Fortnite clip recorded between the CS clips splits
    // the CS category instead of being pushed below it.
    assert_eq!(
        layout,
        vec![
            (
                "Counter-Strike 2".to_string(),
                vec!["CS_20261216-230000_30s.mkv".to_string()]
            ),
            (
                "Fortnite".to_string(),
                vec!["FN_20261216-221500_30s.mkv".to_string()]
            ),
            (
                "Counter-Strike 2".to_string(),
                vec!["CS_20261216-220000_30s.mkv".to_string()]
            ),
        ]
    );
}

#[test]
fn preview_navigation_arms_grid_focus_and_scroll() {
    let mut gallery = Gallery::new(Vec::new(), egui::Context::default());
    // Settled state of an unrelated jump must not leak into the arming.
    gallery.highlight_y = Some(123.0);
    gallery.highlight_scroll = false;
    let path = PathBuf::from("C:/days_ago.mp4");
    gallery.focus_and_scroll_to(&path);
    assert_eq!(gallery.focused_clip.as_deref(), Some(path.as_path()));
    assert_eq!(gallery.highlight.as_deref(), Some(path.as_path()));
    assert!(gallery.highlight_scroll);
    assert!(gallery.highlight_y.is_none());
    // Closing the preview from outside (Gallery tab) with nothing open
    // is a no-op, not a state clear.
    gallery.begin_close_preview();
    assert!(gallery.selected.is_none());
}

#[test]
fn duration_formatting() {
    assert_eq!(format_duration(0.0), "0s");
    assert_eq!(format_duration(42.4), "42s");
    assert_eq!(format_duration(42.6), "43s");
    assert_eq!(format_duration(60.0), "1m");
    assert_eq!(format_duration(90.0), "1m 30s");
    assert_eq!(format_duration(605.0), "10m 5s");
    assert_eq!(format_duration(3599.6), "1h");
    assert_eq!(format_duration(3660.0), "1h 1m");
    assert_eq!(format_duration(3723.0), "1h 2m 3s");
}

#[test]
fn scrub_time_shows_tenths() {
    assert_eq!(format_time_precise(0.0), "0:00.0");
    assert_eq!(format_time_precise(83.44), "1:23.4");
    assert_eq!(format_time_precise(83.46), "1:23.5");
    // Rounds up into the next minute instead of printing `0:60.0`.
    assert_eq!(format_time_precise(59.96), "1:00.0");
    assert_eq!(format_time_precise(-3.0), "0:00.0");
}

#[test]
fn exported_clip_is_highlighted_until_opened() {
    let mut gallery = Gallery::new(Vec::new(), egui::Context::default());
    gallery.filter = Filter::Favorites;
    gallery.search = "nothing".into();
    let path = PathBuf::from("export.mp4");
    gallery.export_finished(path.clone(), None, Lang::En);
    assert_eq!(gallery.highlight.as_deref(), Some(path.as_path()));
    assert!(gallery.highlight_scroll);
    assert!(gallery.filter == Filter::All);
    assert!(gallery.search.is_empty());
    // Opening a different clip keeps the highlight...
    gallery.open_clip(&Clip {
        path: PathBuf::from("other.mp4"),
        group: String::new(),
        size: 0,
        mtime: 0,
    });
    assert_eq!(gallery.highlight.as_deref(), Some(path.as_path()));
    // ...opening the highlighted clip clears it.
    gallery.open_clip(&Clip {
        path: path.clone(),
        group: String::new(),
        size: 0,
        mtime: 0,
    });
    assert!(gallery.highlight.is_none());
    assert!(!gallery.highlight_scroll);
}

#[test]
fn renamed_exports_keep_the_game_stored_in_the_video() {
    let root = tempfile::tempdir().unwrap();
    let input = root.path().join("source.mp4");
    let output = root.path().join("outputs");
    let args = [
        "-f",
        "lavfi",
        "-i",
        "testsrc2=size=160x90:rate=24",
        "-t",
        "1",
        "-c:v",
        "libx264",
        "-threads",
        "1",
        input.to_str().unwrap(),
    ]
    .map(str::to_owned);
    let generated = ffmpeg::run_process(&ffmpeg::ffmpeg_path(), &args).unwrap();
    assert!(
        generated.status.success(),
        "{}",
        String::from_utf8_lossy(&generated.stderr)
    );

    for extension in ["mp4", "mkv"] {
        let path = output.join(format!("export.{extension}"));
        let crop = cutgut::plan::CropBox {
            x: 0,
            y: 0,
            w: 144,
            h: 80,
            ratio_type: "custom".into(),
        };
        ffmpeg::encode_video_with_game(
            input.to_str().unwrap(),
            path.to_str().unwrap(),
            0.0,
            1.0,
            20.0,
            "auto",
            Some(cutgut::plan::VideoCodec::H264),
            "fast",
            Some(false),
            (extension == "mkv").then_some(&crop),
            Some("Valorant"),
            None,
            None,
            &mut |_| {},
            &ffmpeg::CancellationToken::new(),
        )
        .unwrap();
        std::fs::rename(path, output.join(format!("Mój najlepszy klip.{extension}"))).unwrap();
    }

    let cache = root.path().join("cache");
    let mut groups = Vec::new();
    let mut updates = Vec::new();
    for _ in 0..2 {
        scan_gallery(
            std::slice::from_ref(&root.path().to_path_buf()),
            &output,
            &BTreeMap::new(),
            &cache,
            &AtomicBool::new(false),
            |(result, _), finished| {
                groups = result;
                updates.push(finished);
                true
            },
        );
    }
    assert_eq!(updates, [false, true, true]);
    let valorant = groups.iter().find(|(game, _)| game == "Valorant").unwrap();
    assert_eq!(valorant.1.len(), 2);
}

#[test]
fn clicking_the_active_game_chip_returns_to_the_previous_filter() {
    let root = tempfile::tempdir().unwrap();
    let ctx = egui::Context::default();
    let mut gallery = Gallery::new(vec![root.path().to_string_lossy().into_owned()], ctx);
    gallery.filter_before_group = Filter::Favorites;
    gallery.filter = Filter::Group("Valorant".to_owned());

    assert_eq!(gallery.chip_filter("Valorant", true), Filter::Favorites);
    assert_eq!(
        gallery.chip_filter("Overwatch 2", false),
        Filter::Group("Overwatch 2".to_owned())
    );
}

#[test]
fn texture_budget_evicts_least_recently_used_thumbnails_but_keeps_visible_ones() {
    let root = tempfile::tempdir().unwrap();
    let ctx = egui::Context::default();
    let mut gallery = Gallery::new(
        vec![root.path().to_string_lossy().into_owned()],
        ctx.clone(),
    );
    // Fifteen 16 MiB thumbnails: 240 MiB against a 128 MiB budget.
    let each = 16 * 1024 * 1024;
    let mut keys = Vec::new();
    for index in 0..15 {
        let key = format!("clip-{index}.mp4");
        gallery.insert_texture(
            key.clone(),
            ctx.load_texture(
                key.clone(),
                egui::ColorImage::filled([1, 1], Color32::WHITE),
                egui::TextureOptions::LINEAR,
            ),
            each,
        );
        gallery.thumb_versions.insert(key.clone(), (0, 0));
        keys.push(key);
    }
    assert_eq!(gallery.texture_bytes_total, 15 * each);

    // A hit makes clip-1 the most recently used; clip-0 is on screen.
    gallery.touch_texture(&keys[1]);
    let visible = vec![keys[0].clone()];
    gallery.trim_textures(&visible);

    assert!(gallery.texture_bytes_total <= gallery.texture_budget_bytes);
    assert_eq!(gallery.textures.len(), 8);
    assert!(
        gallery.textures.contains_key(&keys[0]),
        "a thumbnail on screen must never be evicted"
    );
    assert!(
        gallery.textures.contains_key(&keys[1]),
        "a recently used thumbnail must outlive older unused ones"
    );
    assert!(
        !gallery.textures.contains_key(&keys[2]),
        "the oldest unused thumbnail should be released first"
    );
    assert!(
        !gallery.thumb_versions.contains_key(&keys[2]),
        "an evicted texture must be requestable again"
    );
    assert_eq!(gallery.texture_order.len(), gallery.textures.len());

    gallery.trim_textures(&visible);
    assert_eq!(gallery.textures.len(), 8);
}

#[test]
fn system_gpu_budget_controls_texture_eviction() {
    let ctx = egui::Context::default();
    let system = crate::settings::SystemSettings {
        gpu_texture_budget_mib: 64,
        ..crate::settings::SystemSettings::default()
    };
    let mut gallery = Gallery::new_with_system(Vec::new(), ctx.clone(), system);
    let each = 16 * 1024 * 1024;
    for index in 0..8 {
        let key = format!("budget-{index}.mp4");
        gallery.insert_texture(
            key,
            ctx.load_texture(
                format!("budget-{index}"),
                egui::ColorImage::filled([1, 1], Color32::WHITE),
                egui::TextureOptions::LINEAR,
            ),
            each,
        );
    }

    gallery.trim_textures(&[]);

    assert_eq!(gallery.texture_budget_bytes, 64 * 1024 * 1024);
    assert_eq!(gallery.texture_bytes_total, 64 * 1024 * 1024);
    assert_eq!(gallery.textures.len(), 4);
}

#[test]
fn a_cancelled_scan_publishes_nothing() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("clip.mp4"), []).unwrap();
    let cancelled = AtomicBool::new(true);
    let mut published = 0;
    scan_gallery(
        std::slice::from_ref(&root.path().to_path_buf()),
        &PathBuf::new(),
        &BTreeMap::new(),
        root.path(),
        &cancelled,
        |_, _| {
            published += 1;
            true
        },
    );
    assert_eq!(published, 0, "a superseded scan must stay silent");
}

#[test]
fn refreshing_keeps_unchanged_thumbnails() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("clip.mp4");
    std::fs::write(&path, []).unwrap();
    let clip = Clip::from_video_path(&path, "Test").unwrap();
    let key = path.to_string_lossy().into_owned();
    let ctx = egui::Context::default();
    let mut gallery = Gallery::new(
        vec![root.path().to_string_lossy().into_owned()],
        ctx.clone(),
    );
    gallery.textures.insert(
        key.clone(),
        ctx.load_texture(
            "thumbnail",
            egui::ColorImage::filled([1, 1], Color32::WHITE),
            egui::TextureOptions::LINEAR,
        ),
    );
    gallery
        .thumb_versions
        .insert(key.clone(), (clip.mtime, clip.size));
    let texture = gallery.textures[&key].id();
    gallery.reload();
    assert_eq!(gallery.textures[&key].id(), texture);
    for _ in 0..100 {
        gallery.poll_scan();
        if gallery.scan.is_none() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(gallery.scanned);
    gallery.close_modal();
    assert_eq!(gallery.textures[&key].id(), texture);
}

#[test]
fn output_filter_keeps_custom_exports_with_their_source_game() {
    let root = tempfile::tempdir().unwrap();
    let output = root.path().join("outputs");
    std::fs::create_dir(&output).unwrap();
    let custom = output.join("My highlight.mp4");
    let dated = output.join("Counter-strike 2 2026.11.06 - 18.43.09.03.DVR - CG 2026-11-12.mp4");
    let unknown = output.join("older clip.mp4");
    let legacy = output
        .join("CutGut_Counter-strike 2 2026.11.03 - 21.03.43.08.DVR_16_9_20261104_212854.mp4");
    for path in [&custom, &dated, &legacy, &unknown] {
        std::fs::write(path, []).unwrap();
    }
    let games = BTreeMap::from([(custom.clone(), "Counter-Strike 2".into())]);
    let (groups, paths) = super::scan::scan_with_output(
        media::scan_gallery(root.path()),
        media::scan_gallery(&output),
        &output,
        &games,
        &GameCache::new(),
    );
    assert_eq!(paths.len(), 4);
    let clips = &groups
        .iter()
        .find(|(game, _)| game == "Counter-Strike 2")
        .unwrap()
        .1;
    assert_eq!(clips.len(), 3);
    assert_eq!(
        recording_date(clips.iter().find(|clip| clip.path == custom).unwrap()),
        None
    );
    assert_eq!(
        recording_date(clips.iter().find(|clip| clip.path == dated).unwrap()).as_deref(),
        Some("2026-11-06 18:43")
    );
    assert_eq!(
        groups
            .iter()
            .find(|(game, _)| game == OUTPUT_GROUP)
            .unwrap()
            .1[0]
            .path,
        unknown
    );
}

#[test]
fn minecraft_aliases_form_one_section_in_clip_date_order() {
    let mut folders = Vec::new();
    for (index, name) in [
        "Minecraft",
        "java-runtime-epilson",
        "Base Profile",
        "Counter-strike 2",
    ]
    .into_iter()
    .enumerate()
    {
        folders.push((
            name.into(),
            vec![Clip {
                path: PathBuf::from(format!("{name}.mp4")),
                group: name.into(),
                size: 0,
                mtime: index as u64,
            }],
        ));
    }
    let groups = group_games(folders);
    assert_eq!(groups.len(), 2);
    assert_eq!(groups[0].0, "Counter-Strike 2");
    assert_eq!(groups[1].0, "Minecraft");
    let minecraft = &groups[1].1;
    assert!(minecraft.iter().all(|clip| clip.group == "Minecraft"));
    assert_eq!(
        minecraft.iter().map(|clip| clip.mtime).collect::<Vec<_>>(),
        [2, 1, 0]
    );
}

#[test]
fn scrolling_gallery_grid_hides_and_restores_filters() {
    let ctx = egui::Context::default();
    let mut gallery = Gallery::new(Vec::new(), ctx.clone());
    gallery.scanned = true;
    gallery.groups.push((
        "Minecraft".into(),
        (0..40)
            .map(|id| Clip {
                path: PathBuf::from(format!("{id}.mp4")),
                group: "Minecraft".into(),
                size: 0,
                mtime: id,
            })
            .collect(),
    ));
    let mut frame = |wheel: f32, scroll_locked: bool| {
        let mut input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(1000.0, 650.0))),
            ..Default::default()
        };
        input
            .events
            .push(egui::Event::PointerMoved(egui::pos2(450.0, 350.0)));
        if wheel != 0.0 {
            input.events.push(egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, wheel),
                modifiers: egui::Modifiers::NONE,
            });
        }
        let _ = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                gallery.ui(ui, ctx, Lang::Pl, false, scroll_locked)
            });
        });
        gallery.filters_open
    };
    assert!(frame(0.0, false));
    assert!(frame(-100.0, true));
    assert!(!frame(-100.0, false));
    assert!(frame(100.0, false));
}

mod usage_tests {
    use super::super::*;

    fn clip(path: &str, size: u64) -> Clip {
        Clip {
            path: PathBuf::from(path),
            group: String::new(),
            size,
            mtime: 0,
        }
    }

    #[test]
    fn category_stats_and_usage_agree() {
        let mut gallery = Gallery::new(Vec::new(), egui::Context::default());
        gallery.groups = vec![
            (
                "Game A".to_owned(),
                vec![clip("C:/a1.mp4", 100), clip("C:/a2.mp4", 300)],
            ),
            ("Game B".to_owned(), vec![clip("C:/b1.mp4", 600)]),
        ];
        gallery.imported = vec![clip("C:/i.mp4", 1_000)];

        assert_eq!(gallery.total_bytes(), 2_000);
        assert_eq!(
            gallery.category_stats(&Filter::Group("Game A".to_owned())),
            (2, 400, 300)
        );
        assert_eq!(gallery.category_stats(&Filter::All), (4, 2_000, 1_000));

        let usage = gallery.usage(Lang::En);
        assert_eq!(usage.len(), 3);
        assert_eq!(usage[0].name, "Imported");
        assert_eq!(usage[0].size, 1_000);
        assert_eq!(usage[0].count, 1);
        assert!(usage[0].game.is_none());
        let game = &usage[1];
        assert_eq!(game.name, "Game B");
        assert_eq!(game.game.as_deref(), Some("Game B"));
        assert_eq!(game.color, category_color("Game B"));
    }

    fn timed_clip(path: &str, size: u64, mtime: u64) -> Clip {
        Clip {
            path: PathBuf::from(path),
            group: String::new(),
            size,
            mtime,
        }
    }

    #[test]
    fn storage_limit_switch_off_drops_alert_and_poll() {
        use super::super::usage::STORAGE_GB_BYTES;
        let ctx = egui::Context::default();
        let mut gallery = Gallery::new(Vec::new(), ctx.clone());
        gallery.set_clip_storage_limit(50, ClipStorageLimitAction::WarnOverlay, true, "C:/clips");
        gallery.storage_alert_pending = true;
        gallery.storage_notify_pending = true;
        // Switching the limit off drops the raised alert at once.
        gallery.set_clip_storage_limit(50, ClipStorageLimitAction::WarnOverlay, false, "C:/clips");
        assert!(!gallery.storage_alert_pending);
        assert!(!gallery.storage_notify_pending);
        // ... and the poll stays inert even far over the budget.
        gallery.storage_snapshot_used = 10_000 * STORAGE_GB_BYTES;
        gallery.poll_storage_limit(&ctx, Lang::En, None);
        assert!(!gallery.storage_alert_pending);
        assert!(!gallery.storage_limit_enabled);
    }

    #[test]
    fn storage_alert_visibility_and_silence_window() {
        use super::super::usage::{storage_alert_visible, STORAGE_GB_BYTES};
        let limit = 50 * STORAGE_GB_BYTES;
        let over = limit + 1;
        assert!(!storage_alert_visible(limit, limit, None));
        assert!(storage_alert_visible(over, limit, None));
        assert!(!storage_alert_visible(over, 0, None), "no limit, no alert");
        // Ignored at 60 GB: silent until usage reaches 65 GB.
        let silenced = 60 * STORAGE_GB_BYTES;
        assert!(!storage_alert_visible(
            silenced + 4 * STORAGE_GB_BYTES,
            limit,
            Some(silenced)
        ));
        assert!(storage_alert_visible(
            silenced + 5 * STORAGE_GB_BYTES,
            limit,
            Some(silenced)
        ));
    }

    #[test]
    fn auto_delete_plan_trims_oldest_until_limit() {
        use super::super::usage::auto_delete_plan;
        let clips = [
            clip("C:/old.mp4", 30),
            clip("C:/mid.mp4", 30),
            clip("C:/new.mp4", 30),
        ];
        // 90 used, limit 50: the two oldest go, then 30 <= 50 stops it.
        let plan = auto_delete_plan(clips.iter(), 90, 50);
        assert_eq!(
            plan,
            vec![PathBuf::from("C:/old.mp4"), PathBuf::from("C:/mid.mp4")]
        );
        // Already at/under the limit, or limit off: nothing to trim.
        assert!(auto_delete_plan(clips.iter(), 50, 50).is_empty());
        assert!(auto_delete_plan(clips.iter(), 90, 0).is_empty());
        // Favorites are pre-filtered by the poll, so the plan walks the
        // remaining unpinned clips oldest-first.
        let unpinned: Vec<&Clip> = clips
            .iter()
            .filter(|clip| clip.path.as_path() != Path::new("C:/old.mp4"))
            .collect();
        let plan = auto_delete_plan(unpinned.into_iter(), 90, 50);
        assert_eq!(
            plan,
            vec![PathBuf::from("C:/mid.mp4"), PathBuf::from("C:/new.mp4")]
        );
    }

    #[test]
    fn delete_clip_files_removes_video_and_sidecar() {
        use super::super::usage::{clip_sidecar_path, delete_clip_files};
        let dir = tempfile::tempdir().expect("tempdir");
        let video = dir.path().join("clip.mp4");
        let sidecar = clip_sidecar_path(&video);
        std::fs::write(&video, b"video").expect("write clip");
        std::fs::write(&sidecar, b"{}").expect("write sidecar");
        delete_clip_files(&video).expect("delete");
        assert!(!video.exists());
        assert!(!sidecar.exists());
        assert!(
            delete_clip_files(&video).is_err(),
            "a missing clip is an error"
        );
    }

    #[test]
    fn storage_lists_sort_and_cap() {
        let mut gallery = Gallery::new(Vec::new(), egui::Context::default());
        gallery.storage_snapshot = (0..12)
            .map(|i| timed_clip(&format!("C:/c{i}.mp4"), 100 + i, i))
            .collect();
        let largest = gallery.storage_largest_clips();
        assert_eq!(largest.len(), super::super::usage::STORAGE_LIST_COUNT);
        assert_eq!(largest[0].path, PathBuf::from("C:/c11.mp4"));
        let oldest = gallery.storage_oldest_clips();
        assert_eq!(oldest.len(), super::super::usage::STORAGE_LIST_COUNT);
        assert_eq!(oldest[0].path, PathBuf::from("C:/c0.mp4"));
        assert_eq!(oldest[1].mtime, 1);
    }

    #[test]
    fn set_clip_storage_limit_resets_only_on_change() {
        let mut gallery = Gallery::new(Vec::new(), egui::Context::default());
        gallery.set_clip_storage_limit(50, ClipStorageLimitAction::WarnOverlay, true, "C:/clips");
        gallery.storage_snapshot_used = 123;
        gallery.storage_silenced_at = Some(100);
        gallery.storage_alert_pending = true;
        // The same values are pushed every frame: state stays untouched.
        gallery.set_clip_storage_limit(50, ClipStorageLimitAction::WarnOverlay, true, "C:/clips");
        assert_eq!(gallery.clip_storage_used_bytes(), 123);
        assert!(gallery.storage_alert_pending);
        // A real change resets the snapshot, the silence and selection.
        gallery.set_clip_storage_limit(60, ClipStorageLimitAction::WarnOverlay, true, "C:/clips");
        assert_eq!(gallery.clip_storage_used_bytes(), 0);
        assert_eq!(gallery.storage_silenced_at, None);
        assert!(!gallery.storage_alert_pending);
        assert!(gallery.storage_snapshot_dirty);
    }
}

#[test]
fn grid_navigation_moves_by_row_within_a_section() {
    use super::grid::{nav_target, NavKey};
    // Two sections: 10 clips, then 3; four columns.
    let sections = [(0, 10), (10, 13)];
    let at = |index| nav_target(Some(index), &sections, 4, NavKey::Down);
    assert_eq!(at(5), Some(9));
    assert_eq!(at(8), Some(8), "already on the last row: Down stays");
    assert_eq!(at(9), Some(9), "last row keeps its column and stays");
    assert_eq!(at(12), Some(12), "short last section has no row below");
    assert_eq!(nav_target(Some(5), &sections, 4, NavKey::Up), Some(1));
    assert_eq!(nav_target(Some(1), &sections, 4, NavKey::Up), Some(1));
}

#[test]
fn grid_navigation_steps_across_sections_and_seeds_from_nothing() {
    use super::grid::{nav_target, NavKey};
    let sections = [(0, 10), (10, 13)];
    assert_eq!(nav_target(Some(9), &sections, 4, NavKey::Right), Some(10));
    assert_eq!(nav_target(Some(10), &sections, 4, NavKey::Left), Some(9));
    assert_eq!(nav_target(Some(0), &sections, 4, NavKey::Left), Some(0));
    assert_eq!(nav_target(Some(12), &sections, 4, NavKey::Right), Some(12));
    assert_eq!(nav_target(Some(7), &sections, 4, NavKey::Home), Some(0));
    assert_eq!(nav_target(Some(7), &sections, 4, NavKey::End), Some(9));
    assert_eq!(nav_target(Some(11), &sections, 4, NavKey::Home), Some(10));
    assert_eq!(nav_target(Some(11), &sections, 4, NavKey::End), Some(12));
    // Nothing focused yet: the first key press seeds an edge clip.
    assert_eq!(nav_target(None, &sections, 4, NavKey::Right), Some(0));
    assert_eq!(nav_target(None, &sections, 4, NavKey::Down), Some(0));
    assert_eq!(nav_target(None, &sections, 4, NavKey::Home), Some(0));
    assert_eq!(nav_target(None, &sections, 4, NavKey::Left), Some(12));
    assert_eq!(nav_target(None, &sections, 4, NavKey::Up), Some(12));
    assert_eq!(nav_target(None, &sections, 4, NavKey::End), Some(12));
    assert_eq!(nav_target(None, &[], 4, NavKey::Right), None);
    assert_eq!(nav_target(Some(0), &[(0, 1)], 4, NavKey::Down), Some(0));
}

#[test]
fn filters_match_name_game_favorite_and_tags_case_insensitively() {
    use super::clip_matches_filters;
    let mut library = Library::default();
    let clip = Clip {
        path: PathBuf::from("C:/Clips/Overwatch 2/clutch_play.mp4"),
        group: "Overwatch 2".into(),
        size: 0,
        mtime: 0,
    };
    library.favorites.insert(clip.path.clone());
    library.add_tag(&clip.path, "Clutch");
    library.add_tag(&clip.path, "Funny");

    // Name match is case-insensitive.
    let mut tags = BTreeSet::new();
    assert!(clip_matches_filters(
        &clip,
        &library,
        "CLUTCH_PLAY",
        &tags,
        false
    ));
    assert!(!clip_matches_filters(
        &clip, &library, "missing", &tags, false
    ));

    // Favorites toggle.
    assert!(clip_matches_filters(&clip, &library, "", &tags, true));
    library.favorites.clear();
    assert!(!clip_matches_filters(&clip, &library, "", &tags, true));

    // Tag filter is AND and case-insensitive.
    library.favorites.insert(clip.path.clone());
    tags.insert("clutch".to_owned());
    tags.insert("FUNNY".to_owned());
    assert!(clip_matches_filters(&clip, &library, "", &tags, false));
    tags.insert("bug".to_owned());
    assert!(!clip_matches_filters(&clip, &library, "", &tags, false));
}

#[test]
fn moving_a_clip_carries_its_sidecar_and_renames_on_collision() {
    use super::{clip_sidecar_path, move_clip_with_sidecar};
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("Game");
    let target = root.path().join("Other");
    std::fs::create_dir_all(&source).unwrap();
    std::fs::create_dir_all(&target).unwrap();
    let video = source.join("clip.mp4");
    std::fs::write(&video, b"video").unwrap();
    std::fs::write(clip_sidecar_path(&video), b"sidecar").unwrap();

    let moved = move_clip_with_sidecar(&video, &target).unwrap();
    assert_eq!(moved, target.join("clip.mp4"));
    assert!(!video.exists());
    assert_eq!(std::fs::read(&moved).unwrap(), b"video");
    assert_eq!(
        std::fs::read(clip_sidecar_path(&moved)).unwrap(),
        b"sidecar"
    );

    // A second clip with the same name gets " (2)" for both the video and
    // its sidecar, never overwriting the first one.
    let again = source.join("clip.mp4");
    std::fs::write(&again, b"second").unwrap();
    std::fs::write(clip_sidecar_path(&again), b"second sidecar").unwrap();
    let moved_again = move_clip_with_sidecar(&again, &target).unwrap();
    assert_eq!(moved_again, target.join("clip (2).mp4"));
    assert_eq!(std::fs::read(&moved_again).unwrap(), b"second");
    assert_eq!(
        std::fs::read(clip_sidecar_path(&moved_again)).unwrap(),
        b"second sidecar"
    );
    assert_eq!(
        std::fs::read(clip_sidecar_path(&target.join("clip.mp4"))).unwrap(),
        b"sidecar"
    );
}

#[test]
fn invalid_sidecar_move_is_reported_without_moving_the_video() {
    use super::{clip_sidecar_path, move_clip_with_sidecar};
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("Game");
    let target = root.path().join("Other");
    std::fs::create_dir_all(&source).unwrap();
    std::fs::create_dir_all(&target).unwrap();
    let video = source.join("clip.mp4");
    std::fs::write(&video, b"video").unwrap();
    std::fs::create_dir(clip_sidecar_path(&video)).unwrap();

    assert!(move_clip_with_sidecar(&video, &target).is_none());
    assert!(video.exists());
    assert!(!target.join("clip.mp4").exists());
}

#[test]
fn moving_a_clip_retargets_favorites_tags_and_caches() {
    let root = tempfile::tempdir().unwrap();
    let source_dir = root.path().join("Old");
    let target_dir = root.path().join("New");
    std::fs::create_dir_all(&source_dir).unwrap();
    std::fs::create_dir_all(&target_dir).unwrap();
    let source = source_dir.join("clip.mp4");
    std::fs::write(&source, b"video").unwrap();
    let clip = Clip::from_video_path(&source, "Old").unwrap();
    let mut gallery = Gallery::new(
        vec![root.path().to_string_lossy().into_owned()],
        egui::Context::default(),
    );
    gallery.groups = vec![("Old".into(), vec![clip.clone()])];
    gallery.library.favorites.insert(source.clone());
    gallery.library.add_tag(&source, "clutch");
    gallery.marked = vec![source.clone()];
    gallery
        .durations
        .insert(source.to_string_lossy().into_owned(), 12.5);
    gallery.thumb_versions.insert(
        source.to_string_lossy().into_owned(),
        (clip.mtime, clip.size),
    );
    // apply_moved_path drops the stale version for a moved file so the
    // thumbnail is re-probed against its (possibly new) mtime; this test
    // only checks the cache retargeting that survives a pure rename.

    let target = move_clip_with_sidecar(&source, &target_dir).unwrap();
    gallery.library.replace_path(&source, Some(&target));
    gallery.apply_moved_path(&source, &target);

    assert!(gallery.library.favorites.contains(&target));
    assert!(gallery.library.has_tag(&target, "clutch"));
    assert_eq!(gallery.marked, vec![target.clone()]);
    assert_eq!(
        gallery
            .durations
            .get(target.to_string_lossy().as_ref())
            .copied(),
        Some(12.5)
    );
    // The old thumbnail key is gone: a cross-volume copy gets a fresh
    // mtime, so the next frame re-probes and re-caches it under the new key.
    assert!(!gallery
        .thumb_versions
        .contains_key(source.to_string_lossy().as_ref()));
    assert_eq!(gallery.groups[0].1[0].path, target);
    // The game follows the destination folder when no explicit override
    // is stored.
    assert_eq!(gallery.groups[0].1[0].group, "New");
}

#[test]
fn storage_limit_protects_favorites_loaded_from_clip_meta() {
    use super::usage::{auto_delete_candidates, auto_delete_plan};
    use crate::library::Library;
    fn clip(path: &str, size: u64) -> Clip {
        Clip {
            path: PathBuf::from(path),
            group: String::new(),
            size,
            mtime: 0,
        }
    }
    // A library whose favorites came from clip_meta.json (not gallery.txt):
    // both files are merged into the same set, so the storage limit can
    // never trim a starred clip regardless of which format saved it.
    let mut library = Library::default();
    library.favorites.insert(PathBuf::from("C:/Clips/keep.mp4"));
    let clips = [
        clip("C:/Clips/keep.mp4", 30),
        clip("C:/Clips/old.mp4", 30),
        clip("C:/Clips/new.mp4", 30),
    ];
    let candidates = auto_delete_candidates(clips.iter(), &library.favorites, None);
    let plan = auto_delete_plan(candidates, 90, 50);
    assert_eq!(
        plan,
        vec![
            PathBuf::from("C:/Clips/old.mp4"),
            PathBuf::from("C:/Clips/new.mp4")
        ]
    );
    // The clip open in the editor is protected too.
    let protected = Path::new("C:/Clips/old.mp4");
    let candidates = auto_delete_candidates(clips.iter(), &library.favorites, Some(protected));
    let plan = auto_delete_plan(candidates, 90, 50);
    assert_eq!(plan, vec![PathBuf::from("C:/Clips/new.mp4")]);
}

fn text_pos(shape: &egui::Shape, needle: &str) -> Option<egui::Pos2> {
    match shape {
        egui::Shape::Text(text) if text.galley.text() == needle => Some(text.pos),
        egui::Shape::Vec(shapes) => shapes.iter().find_map(|shape| text_pos(shape, needle)),
        _ => None,
    }
}

fn output_text_pos(output: &egui::FullOutput, needle: &str) -> Option<egui::Pos2> {
    output
        .shapes
        .iter()
        .find_map(|clipped| text_pos(&clipped.shape, needle))
}

#[test]
fn clip_menu_hint_waits_for_hover_then_appears_above_the_icon() {
    let ctx = egui::Context::default();
    let cell = egui::Rect::from_min_size(egui::pos2(10.0, 80.0), egui::vec2(44.0, 36.0));
    let run = |time: f64| {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(300.0, 200.0),
            )),
            time: Some(time),
            events: vec![egui::Event::PointerMoved(cell.center())],
            ..Default::default()
        };
        ctx.run(input, |ctx| {
            egui::Area::new(egui::Id::new("clip_menu_hint_test")).show(ctx, |ui| {
                let response = ui.interact(cell, ui.id().with("cell"), egui::Sense::click());
                clip_menu_tooltip(ui, &response, "Copy file");
            });
        })
    };

    assert!(output_text_pos(&run(0.0), "Copy file").is_none());
    assert!(output_text_pos(&run(0.2), "Copy file").is_none());
    // Egui only reports the hover on the following frame, which starts the
    // delay; nothing appears yet at 0.8 s.
    assert!(output_text_pos(&run(0.5), "Copy file").is_none());
    assert!(output_text_pos(&run(0.8), "Copy file").is_none());
    // The tooltip is first shown at 1.0 s (opaque only on the next frame,
    // after its fade-in).
    assert!(output_text_pos(&run(1.0), "Copy file").is_none());
    let shown =
        output_text_pos(&run(1.1), "Copy file").expect("the hint should appear after the delay");
    assert!(shown.y < cell.top(), "the hint should sit above the icon");
}

#[test]
fn merged_sidecar_contains_only_the_mixed_track() {
    let root = tempfile::tempdir().unwrap();
    let original = root.path().join("clip.mkv");
    let output = root.path().join("clip_merged.mkv");
    let manifest = cutgut::clipcap::ClipManifest {
        label: "Game".into(),
        source_kind: "desktop".into(),
        monitor_idx: 0,
        width: 1920,
        height: 1080,
        fps: 60,
        encoder: "h264_nvenc".into(),
        seconds: 60,
        started_unix: 100,
        ended_unix: 160,
        tracks: vec![
            cutgut::clipcap::ClipTrack {
                role: "game".into(),
                label: "Game".into(),
                stream_index: 0,
            },
            cutgut::clipcap::ClipTrack {
                role: "microphone".into(),
                label: "Microphone".into(),
                stream_index: 1,
            },
        ],
    };
    std::fs::write(
        clip_sidecar_path(&original),
        serde_json::to_string(&manifest).unwrap(),
    )
    .unwrap();

    write_merged_sidecar(&original, &output).unwrap();

    let updated: cutgut::clipcap::ClipManifest =
        serde_json::from_slice(&std::fs::read(clip_sidecar_path(&output)).unwrap()).unwrap();
    assert_eq!(updated.label, "Game");
    assert_eq!(updated.tracks.len(), 1);
    assert_eq!(updated.tracks[0].role, "mixed");
    assert_eq!(updated.tracks[0].label, "Mixed");
    assert_eq!(updated.tracks[0].stream_index, 0);
    // Preparing the sibling does not touch the source manifest; recycling
    // the source is a separate, validated step.
    assert!(clip_sidecar_path(&original).is_file());
}

#[test]
fn json_cache_write_skips_identical_content() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("durations.json");
    let mut cache = DurationCache::new();
    cache.insert(PathBuf::from("clip.mkv"), (10, 20, 12.5));

    assert!(write_json_cache_if_changed(&path, &cache).unwrap());
    let first = std::fs::read(&path).unwrap();
    assert!(!write_json_cache_if_changed(&path, &cache).unwrap());
    assert_eq!(std::fs::read(&path).unwrap(), first);

    cache.insert(PathBuf::from("other.mkv"), (11, 21, 13.5));
    assert!(write_json_cache_if_changed(&path, &cache).unwrap());
}
