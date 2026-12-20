//! Unit tests for the `app` module (timeline math, ribbon painting,
//! update helpers, playback ranges, codec hints).
//!
//! Moved verbatim (dedented) from the inline `mod tests` at the end of
//! `app/mod.rs`; the module path stays `crate::app::tests`.

use super::{
    audio_bitrate_split, codec_hint, frame_step_position, preview_track_mix, ribbon_paper_texture,
    ribbon_path, size_delta, tick_label, tick_step, timeline_window, update_is_silenced,
    version_line, zoomed_window, CleanupRequest, OriginalFile, Playback,
};
use cutgut::plan::AudioTrackMode;

/// The scrub area used to be the whole timeline rect, registered after the
/// frame-step buttons, so every click on them was eaten by the drag area and
/// the buttons looked dead.
#[test]
fn the_ruler_buttons_never_overlap_the_scrub_area() {
    use eframe::egui::{pos2, vec2, Rect};
    let rect = Rect::from_min_size(pos2(0.0, 0.0), vec2(1200.0, 111.0));
    let (ruler, strip) = crate::app::CutGutApp::timeline_geometry(rect);
    for hit in crate::app::CutGutApp::ruler_buttons(ruler) {
        assert!(ruler.contains_rect(hit), "{hit:?} is outside the ruler");
        assert!(
            !strip.intersects(hit),
            "{hit:?} overlaps the filmstrip and would lose its clicks"
        );
        assert!(hit.height() >= 18.0, "a {hit:?} tall target is hard to hit");
    }
}

/// The preview used to stop dead at the player's own padding, so a pale tooth
/// of surface stuck out on both sides while the timeline slab, the transport
/// strip and the export band all ran to the surface edge.
#[test]
fn the_preview_stage_reaches_the_timeline_and_transport_edges() {
    use eframe::egui::{pos2, vec2, Rect};
    let bleed = crate::widgets::SURFACE_PADDING;
    // Player content inside a surface whose padding is `bleed`.
    let content = Rect::from_min_size(pos2(10.0, 74.0), vec2(1219.0, 686.0));
    let stage = crate::app::CutGutApp::preview_stage(content);
    assert_eq!(stage.left(), content.left() - bleed, "no tooth on the left");
    assert_eq!(
        stage.right(),
        content.right() + bleed,
        "no tooth on the right"
    );
    assert_eq!(stage.left(), 5.0, "the stage must reach the surface edge");
    // Sideways only: the picture keeps its height, its width is untouched by
    // the backdrop growing around it.
    assert_eq!(stage.top(), content.top());
    assert_eq!(stage.bottom(), content.bottom());
}

/// The ruler and the filmstrip are one slab: a gap between them showed the
/// backdrop through the timeline, and a gap at the bottom left a bright line
/// between the strip and the transport bar.
#[test]
fn the_timeline_is_one_slab_without_gaps() {
    use eframe::egui::{pos2, vec2, Rect};
    let rect = Rect::from_min_size(pos2(12.0, 40.0), vec2(1200.0, 108.0));
    let (ruler, strip) = crate::app::CutGutApp::timeline_geometry(rect);
    assert_eq!(ruler.bottom(), strip.top(), "the bands must touch");
    assert_eq!(ruler.top(), rect.top(), "no backdrop above the ruler");
    assert_eq!(strip.bottom(), rect.bottom(), "no backdrop below the strip");
    assert_eq!(ruler.height(), crate::app::ui_chrome::RULER_HEIGHT);
}

/// The paper is generated once and then kept; a texture that changed per
/// frame would make the ribbon crawl while the download spinner repaints.
#[test]
fn the_ribbon_paper_is_stable_and_actually_grained() {
    use eframe::egui::Color32;
    let first = ribbon_paper_texture();
    let second = ribbon_paper_texture();
    assert_eq!(first.size, second.size);
    assert_eq!(first.pixels, second.pixels);
    let unmarked = Color32::WHITE;
    assert!(
        first
            .pixels
            .iter()
            .any(|pixel| *pixel != unmarked && pixel.r() < 240),
        "the paper came out flat: every texel is nearly white"
    );
}

/// Hand-cut edges may wander, but not so far that the band stops looking
/// like a band or leaves the dialog it is pinned to.
#[test]
fn the_ribbon_outline_stays_near_its_rect() {
    use eframe::egui::{pos2, vec2, Rect};
    let rect = Rect::from_min_size(pos2(10.0, 10.0), vec2(300.0, 39.0));
    let path = ribbon_path(rect, 8.0, 1.5, 5);
    assert!(path.len() > 40, "the outline is too coarse to look painted");
    for point in path {
        assert!(
            rect.expand(3.0).contains(point),
            "{point:?} wandered off the band"
        );
    }
}

/// Both version rows must read the same way, otherwise "0.3.0 (date)" next
/// to "0.2.1 (date)" looks like two different kinds of information.
#[test]
fn the_newest_version_uses_the_current_version_format() {
    assert_eq!(version_line("0.3.0", "2026-11-22"), "0.3.0 (2026-11-22)");
    assert_eq!(version_line("0.3.0", ""), "0.3.0");
    assert_eq!(version_line("0.3.0", "   "), "0.3.0");
}

/// The GitHub mark ships as a white-on-alpha mask. A flattened or fully
/// opaque file would render as a grey square next to the version.
#[test]
fn the_github_mark_keeps_its_transparent_background() {
    let image = image::load_from_memory(include_bytes!("../../assets/github.png"))
        .expect("the embedded GitHub mark must decode")
        .to_rgba8();
    assert_eq!((image.width(), image.height()), (64, 64));
    assert!(
        image.pixels().any(|pixel| pixel.0[3] > 200),
        "the mark itself is missing"
    );
    assert!(
        image.pixels().any(|pixel| pixel.0[3] < 40),
        "the background is opaque, so the icon would paint as a square"
    );
}

#[test]
fn the_size_line_shows_a_signed_change() {
    assert_eq!(size_delta(62_000_000, 59_900_000), "+2.1 MB");
    assert_eq!(size_delta(58_000_000, 59_900_000), "-1.9 MB");
    assert_eq!(size_delta(60_000_000, 60_000_000), "+0.0 MB");
}

#[test]
fn a_silenced_version_stays_quiet_until_it_changes() {
    assert!(update_is_silenced(false, "0.3.0", "0.3.0"));
    assert!(!update_is_silenced(false, "0.3.0", "0.3.1"));
    assert!(!update_is_silenced(true, "0.3.0", "0.3.0"));
    assert!(!update_is_silenced(false, "", "0.3.0"));
}

#[test]
fn cleanup_requires_the_original_and_the_completed_export() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("original.mp4");
    let output = dir.path().join("trim.mp4");
    std::fs::write(&input, b"original").unwrap();
    let request = CleanupRequest {
        original: OriginalFile::read(input.to_str().unwrap()).unwrap(),
        output: output.clone(),
        output_size: 4,
    };
    assert!(!request.files_match());
    std::fs::write(&output, b"trim").unwrap();
    assert!(request.files_match());
    std::fs::write(&input, b"replacement").unwrap();
    assert!(!request.files_match());
}

#[test]
fn full_playback_preserves_positions_outside_the_trim() {
    let full = Playback::Full.range(10.0, 3.0, 7.0);
    assert_eq!(full, (0.0, 10.0));
    assert_eq!(Playback::Full.start_at(1.0, full), 1.0);
    assert_eq!(Playback::Full.start_at(8.0, full), 8.0);
    assert_eq!(Playback::Full.start_at(10.0, full), 0.0);
}

#[test]
fn a_starved_export_points_at_a_better_codec() {
    use cutgut::plan::VideoCodec;
    // A 20 MB cap on a minute of 1080p60 is the case this is for.
    assert_eq!(
        codec_hint(VideoCodec::H264, 0.02, false),
        Some("codec_hint_h264")
    );
    assert_eq!(
        codec_hint(VideoCodec::Hevc, 0.02, false),
        Some("codec_hint_hevc")
    );
    // AV1 is already the best choice, and a remux has no bitrate to argue about.
    assert_eq!(codec_hint(VideoCodec::Av1, 0.02, false), None);
    assert_eq!(codec_hint(VideoCodec::H264, 0.02, true), None);
    // A comfortable bitrate needs no advice.
    assert_eq!(codec_hint(VideoCodec::H264, 0.12, false), None);
}

#[test]
fn separate_tracks_split_the_audio_bitrate_budget_evenly() {
    // Mirrors the encoder: the total is split evenly, floored at 32 kbps
    // a track, and a mix (or a single track) keeps the whole budget.
    assert_eq!(
        audio_bitrate_split(96, 3, AudioTrackMode::Separate),
        Some((96, Some(32)))
    );
    assert_eq!(
        audio_bitrate_split(96, 4, AudioTrackMode::Separate),
        Some((96, Some(32)))
    );
    assert_eq!(
        audio_bitrate_split(128, 2, AudioTrackMode::Separate),
        Some((128, Some(64)))
    );
    assert_eq!(
        audio_bitrate_split(96, 3, AudioTrackMode::Mix),
        Some((96, None))
    );
    assert_eq!(
        audio_bitrate_split(96, 1, AudioTrackMode::Separate),
        Some((96, None))
    );
    // Nothing selected, or no re-encoded audio budget: no indicator.
    assert_eq!(audio_bitrate_split(96, 0, AudioTrackMode::Mix), None);
    assert_eq!(audio_bitrate_split(0, 2, AudioTrackMode::Mix), None);
}

#[test]
fn the_preview_mix_only_carries_checked_tracks() {
    use cutgut::plan::AudioStreamInfo;
    let stream = |ordinal| AudioStreamInfo {
        ordinal,
        codec: "aac".to_string(),
        channels: 2,
        title: String::new(),
    };
    let streams = vec![stream(0), stream(1), stream(2)];
    // Unchecked tracks are not in the mix: the preview must not play them.
    assert_eq!(
        preview_track_mix(&streams, Some(&[false, true, true]), None),
        Some(vec![(1, 100.0), (2, 100.0)])
    );
    // Everything unchecked is an empty mix — the player runs silent.
    assert_eq!(
        preview_track_mix(&streams, Some(&[false, false, false]), None),
        Some(Vec::new())
    );
    assert_eq!(
        preview_track_mix(&streams, Some(&[true, true, true]), None),
        Some(vec![(0, 100.0), (1, 100.0), (2, 100.0)])
    );
    // No selection yet or a stale-length one keeps the player's plain
    // stream (None).
    assert_eq!(preview_track_mix(&streams, None, None), None);
    assert_eq!(
        preview_track_mix(&streams, Some(&[true, false]), None),
        None
    );
    // A single track also keeps the plain stream while it is checked at
    // 100%, but a mute or a level change has to reach the player.
    assert_eq!(preview_track_mix(&streams[..1], Some(&[true]), None), None);
    assert_eq!(
        preview_track_mix(&streams[..1], Some(&[false]), None),
        Some(Vec::new())
    );
    assert_eq!(
        preview_track_mix(&streams[..1], Some(&[true]), Some(&[40.0])),
        Some(vec![(0, 40.0)])
    );
    // Card gains ride along per checked track; missing entries keep 100%.
    assert_eq!(
        preview_track_mix(&streams, Some(&[true, true, false]), Some(&[50.0, 150.0])),
        Some(vec![(0, 50.0), (1, 150.0)])
    );
}

#[test]
fn the_timeline_shows_the_whole_clip_unless_zoomed() {
    assert_eq!(timeline_window(1.0, 0.0, 20.0), (0.0, 20.0));
    // A stray view_start cannot scroll past the end.
    assert_eq!(timeline_window(1.0, 50.0, 20.0), (0.0, 20.0));
    // Zooming in keeps the window inside the clip.
    let (start, span) = timeline_window(4.0, 100.0, 20.0);
    assert_eq!(span, 5.0);
    assert_eq!(start, 15.0);
}

#[test]
fn zooming_keeps_the_anchor_where_it_is_on_screen() {
    // Zooming around the 60 % mark of the visible window keeps it there.
    let (zoom, start) = zoomed_window(2.0, 0.0, 20.0, 2.0, 6.0);
    assert_eq!(zoom, 4.0);
    let (start_after, span_after) = timeline_window(zoom, start, 20.0);
    assert!(((6.0 - start_after) / span_after - 0.6).abs() < 1e-9);

    // An anchor outside the window stays clamped to the near edge.
    let (zoom, start) = zoomed_window(2.0, 0.0, 20.0, 2.0, 17.0);
    let (start_after, span_after) = timeline_window(zoom, start, 20.0);
    assert!(((17.0 - start_after) / span_after - 1.0).abs() < 1e-9);

    // Zooming out all the way lands back on the whole clip.
    let (zoom, start) = zoomed_window(1.0, 0.0, 20.0, 0.1, 12.0);
    assert_eq!(zoom, 1.0);
    assert_eq!(timeline_window(zoom, start, 20.0), (0.0, 20.0));
}

#[test]
fn frame_steps_land_on_frame_boundaries_and_never_drift() {
    let fps: f64 = 59.94;
    let mut position = 0.0;
    for step in 1..=300 {
        position = frame_step_position(position, fps, 1, 20.0);
        let index = (position * fps).round() as i64;
        assert_eq!(index, step, "step {step} landed on frame {index}");
    }
    // Both ends clamp instead of running off the clip.
    assert_eq!(frame_step_position(19.99, fps, 30, 20.0), 20.0);
    assert_eq!(frame_step_position(0.0, fps, -1, 20.0), 0.0);
}

#[test]
fn the_ruler_picks_steps_that_fit_and_labels_them_uniquely() {
    // Wide view: seconds. Zoomed in: fractions of a second.
    assert_eq!(tick_step(50.0), 2.0);
    assert_eq!(tick_step(200.0), 0.5);
    assert_eq!(tick_step(5000.0), 0.05);
    assert_eq!(tick_label(75.0, 1.0), "1:15");
    assert_eq!(tick_label(0.5, 0.5), "0:00.5");
    assert_eq!(tick_label(0.05, 0.05), "0:00.05");
}

#[test]
fn trim_preview_always_starts_at_in_and_ends_at_out() {
    let trim = Playback::Trim.range(10.0, 3.0, 7.0);
    assert_eq!(trim, (3.0, 7.0));
    for position in [1.0, 4.0, 8.0] {
        assert_eq!(Playback::Trim.start_at(position, trim), 3.0);
    }
}

/// The autostart Run value carries the quoted exe path plus
/// `--autostart`: spaces in the path must not split the command line,
/// and the flag is what keeps the login launch hidden in the tray.
#[cfg(windows)]
#[test]
fn autostart_command_quotes_the_exe_path() {
    let exe = std::path::Path::new(r"C:\Program Files\CutGut\cutgut-gui.exe");
    assert_eq!(
        super::system::autostart_command(exe),
        "\"C:\\Program Files\\CutGut\\cutgut-gui.exe\" --autostart"
    );
}
