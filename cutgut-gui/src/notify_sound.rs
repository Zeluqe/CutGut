//! Audible cue for a finished clip.
//!
//! The editor itself is silent, so a clip saved in the background — the window
//! may be hidden in the tray while the hotkey does its work — would otherwise
//! go unnoticed. The cue is a short two-note chime written once into the
//! config directory and handed to whatever player the system has, so it needs
//! no sound theme and no audio library of its own.

/// Plays the "clip saved" chime. Returns immediately: the sound is played on
/// its own thread so the UI never waits for an audio device.
#[cfg(target_os = "linux")]
pub use imp::clip_saved;

/// Windows keeps its behaviour: no cue.
#[cfg(not(target_os = "linux"))]
pub fn clip_saved() {}

#[cfg(target_os = "linux")]
mod imp {
    use std::path::Path;

    const RATE: u32 = 48_000;
    /// Enough for both notes to ring out.
    const DURATION: f32 = 0.34;
    /// Players tried in order; the first one that starts wins.
    const PLAYERS: [(&str, &[&str]); 3] = [("pw-play", &[]), ("paplay", &[]), ("aplay", &["-q"])];

    pub fn clip_saved() {
        std::thread::spawn(|| {
            if let Err(error) = play() {
                crate::log::write("sound", format!("clip cue failed: {error}"));
            }
        });
    }

    fn play() -> Result<(), String> {
        let path = crate::settings::config_dir().join("clip-saved.wav");
        if !path.is_file() {
            write_wav(&path)?;
        }
        let mut last = "no audio player found (tried pw-play, paplay, aplay)".to_owned();
        for (player, args) in PLAYERS {
            let mut command = std::process::Command::new(player);
            command.args(args).arg(&path);
            match command.spawn() {
                Ok(mut child) => {
                    let _ = child.wait();
                    return Ok(());
                }
                Err(error) => last = format!("{player}: {error}"),
            }
        }
        Err(last)
    }

    fn write_wav(path: &Path) -> Result<(), String> {
        let samples = chime();
        let mut data = Vec::with_capacity(44 + samples.len() * 2);
        data.extend(b"RIFF");
        data.extend((36 + samples.len() as u32 * 2).to_le_bytes());
        data.extend(b"WAVEfmt ");
        data.extend(16u32.to_le_bytes());
        data.extend(1u16.to_le_bytes()); // PCM
        data.extend(1u16.to_le_bytes()); // mono
        data.extend(RATE.to_le_bytes());
        data.extend((RATE * 2).to_le_bytes());
        data.extend(2u16.to_le_bytes());
        data.extend(16u16.to_le_bytes());
        data.extend(b"data");
        data.extend((samples.len() as u32 * 2).to_le_bytes());
        for sample in samples {
            data.extend(sample.to_le_bytes());
        }
        // Written beside the target and renamed, so a play that starts while
        // this runs never reads a half-written file.
        let temp = path.with_extension("wav.tmp");
        std::fs::write(&temp, data).map_err(|e| format!("write {}: {e}", temp.display()))?;
        std::fs::rename(&temp, path).map_err(|e| format!("rename {}: {e}", temp.display()))
    }

    /// A rising fifth: the first note decays under the second, and both are
    /// faded at the edges so nothing clicks.
    fn chime() -> Vec<i16> {
        let frames = (RATE as f32 * DURATION) as usize;
        let mut samples = Vec::with_capacity(frames);
        for frame in 0..frames {
            let t = frame as f32 / RATE as f32;
            let mut value = 0.0f32;
            for (frequency, start, decay) in
                [(880.0f32, 0.0f32, 14.0f32), (1318.5f32, 0.09f32, 11.0f32)]
            {
                if t >= start {
                    let elapsed = t - start;
                    value += (2.0 * std::f32::consts::PI * frequency * elapsed).sin()
                        * (-elapsed * decay).exp();
                }
            }
            let edge = (t / 0.004).min((DURATION - t) / 0.02).clamp(0.0, 1.0);
            samples.push((value * edge * 0.32 * i16::MAX as f32) as i16);
        }
        samples
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn the_cue_is_a_whole_headered_wav_that_is_audible_and_never_clips() {
            let path = std::env::temp_dir().join("cutgut-clip-saved-test.wav");
            write_wav(&path).expect("the cue is written");
            let data = std::fs::read(&path).expect("the cue is readable");
            assert_eq!(&data[0..4], b"RIFF");
            assert_eq!(&data[8..12], b"WAVE");
            assert_eq!(u16::from_le_bytes([data[20], data[21]]), 1, "PCM");
            assert_eq!(
                u32::from_le_bytes([data[24], data[25], data[26], data[27]]),
                RATE
            );
            let frames = u32::from_le_bytes([data[40], data[41], data[42], data[43]]) as usize / 2;
            assert_eq!(frames, (RATE as f32 * DURATION) as usize);
            assert_eq!(data.len(), 44 + frames * 2);
            let samples: Vec<i16> = data[44..]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|pair| i16::from_le_bytes(*pair))
                .collect();
            let peak = samples.iter().map(|s| (*s as i32).abs()).max().unwrap();
            assert!(peak > 8_000, "too quiet to hear: {peak}");
            assert!(peak < i16::MAX as i32, "clipped");
            assert_eq!(samples[0], 0, "starts with a click");
            assert!(
                samples[frames - 1].abs() < 64,
                "ends with a click: {}",
                samples[frames - 1]
            );
        }
    }
}
