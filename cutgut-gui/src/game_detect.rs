//! Names the game that was in front of the user when a clip was saved.
//!
//! Wayland gives a client no way to ask for the focused window, so the
//! desktop's own tooling answers instead: `kdotool` on KDE Plasma, and
//! `xdotool`/`xprop` for a focused XWayland window anywhere else. A window
//! only counts as a game when it carries a positive signal — Steam's app id
//! on the process (or a `steam_app_<id>` window class) or a binary name from
//! the table below — so the desktop and every ordinary app stay "Desktop".

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// The window the user is looking at.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Focus {
    pub pid: u32,
    pub class: String,
}

/// A game seen in front of the user, and when.
#[derive(Clone, Debug)]
pub struct Sighting {
    pub name: String,
    /// The names the game's audio streams may carry.
    pub aliases: Vec<String>,
    pub at: Instant,
}

/// The game in front of the user, and the names its audio may be recorded
/// under: an audio stream is named after the binary or the window class as
/// often as after the game itself.
#[derive(Clone, Debug)]
pub struct Game {
    pub name: String,
    pub aliases: Vec<String>,
}

/// Longest a desktop tool may take to answer before it is given up on.
const TOOL_TIMEOUT: Duration = Duration::from_millis(1500);

/// Binary and window-class names that are games on their own, for titles
/// that do not come from Steam. Anything not listed here (and not launched
/// by Steam) is the desktop.
const KNOWN: &[(&str, &str)] = &[
    ("among us", "Among Us"),
    ("apex", "Apex Legends"),
    ("r5apex.exe", "Apex Legends"),
    ("counter-strike 2", "Counter-Strike 2"),
    ("cs2", "Counter-Strike 2"),
    ("cs2.exe", "Counter-Strike 2"),
    ("cyberpunk2077.exe", "Cyberpunk 2077"),
    ("dota 2", "Dota 2"),
    ("dota.exe", "Dota 2"),
    ("dota2", "Dota 2"),
    ("eldenring.exe", "Elden Ring"),
    ("ffxiv", "Final Fantasy XIV"),
    ("ffxiv_dx11.exe", "Final Fantasy XIV"),
    ("fortnite", "Fortnite"),
    ("fortniteclient-win64-shipping", "Fortnite"),
    ("fortniteclient-win64-shipping.exe", "Fortnite"),
    ("fortnitelauncher", "Fortnite"),
    ("fortnitelauncher.exe", "Fortnite"),
    (
        "gta3_de.exe",
        "Grand Theft Auto III - The Definitive Edition",
    ),
    (
        "gtavc_de.exe",
        "Grand Theft Auto Vice City - The Definitive Edition",
    ),
    (
        "gta_sa_de.exe",
        "Grand Theft Auto San Andreas - The Definitive Edition",
    ),
    ("hl2_linux", "Half-Life 2"),
    ("league of legends.exe", "League of Legends"),
    ("leagueclient.exe", "League of Legends"),
    ("minecraft", "Minecraft"),
    ("minecraft-launcher", "Minecraft"),
    ("prismlauncher", "Minecraft"),
    ("overwatch", "Overwatch 2"),
    ("overwatch.exe", "Overwatch 2"),
    ("roblox", "Roblox"),
    ("robloxplayerbeta", "Roblox"),
    ("tf_linux64", "Team Fortress 2"),
    ("valorant.exe", "Valorant"),
    ("valorant-win64-shipping", "Valorant"),
    ("witcher3", "The Witcher 3"),
    ("witcher3.exe", "The Witcher 3"),
    ("wow.exe", "World of Warcraft"),
    ("wowclassic.exe", "World of Warcraft"),
];

/// Window titles that are a game and nothing else, for windows whose class
/// and binary name say nothing — an Epic Games launcher title under Wine is
/// one of those. Kept short on purpose: a browser tab must not pass for a
/// game.
const KNOWN_TITLES: &[(&str, &str)] = &[("fortnite", "Fortnite")];

/// The game in front of the user right now, if any.
pub fn current_game() -> Option<Game> {
    let focus = focused_window()?;
    let environ = std::fs::read(format!("/proc/{}/environ", focus.pid)).unwrap_or_default();
    let stem = process_stem(focus.pid).unwrap_or_default();
    let app_id = parse_steam_app_id(&environ).or_else(|| steam_app_id_from_class(&focus.class));
    let name = match app_id {
        // Steam names the game exactly, so its own manifest beats anything
        // the window could tell us.
        Some(app_id) => steam_app_name(&app_id)
            .or_else(window_title)
            .unwrap_or_else(|| format!("steam_app_{app_id}")),
        None => known_game(&focus.class, &stem).or_else(|| known_title(&window_title()?))?,
    };
    // XWayland classes can be namespaced ("wine.cs2"), and the bare name is
    // what the audio stream usually carries.
    let bare = focus.class.rsplit('.').next().unwrap_or_default();
    let mut aliases: Vec<String> = Vec::new();
    for candidate in [stem.as_str(), focus.class.as_str(), bare, name.as_str()] {
        let candidate = candidate.trim();
        if candidate.is_empty()
            || aliases
                .iter()
                .any(|known: &String| known.eq_ignore_ascii_case(candidate))
        {
            continue;
        }
        aliases.push(candidate.to_owned());
    }
    Some(Game { name, aliases })
}

/// The label a clip gets: the last game seen, as long as it was in front
/// within the clip's own window. The hotkey is often pressed after the user
/// alt-tabbed away, and the game is still in the footage.
pub fn label_for(last: Option<&Sighting>, window: Duration) -> String {
    match last {
        Some(sighting) if sighting.at.elapsed() <= window => {
            crate::game_icons::game_name(&sighting.name).to_owned()
        }
        _ => "Desktop".to_owned(),
    }
}

fn focused_window() -> Option<Focus> {
    let pid = tool(&["kdotool", "getactivewindow", "getwindowpid"])
        .and_then(|text| text.trim().parse().ok());
    let class = tool(&["kdotool", "getactivewindow", "getwindowclassname"])
        .map(|text| text.trim().to_owned())
        .filter(|class| !class.is_empty());
    if pid.is_some() || class.is_some() {
        return Some(Focus {
            pid: pid.unwrap_or(0),
            class: class.unwrap_or_default(),
        });
    }
    // No kdotool, or nothing it can see: an XWayland window still answers.
    let id = tool(&["xdotool", "getactivewindow"])?;
    let id = id.trim();
    if id.is_empty() {
        return None;
    }
    let pid = tool(&["xdotool", "getwindowpid", id])
        .and_then(|text| text.trim().parse().ok())
        .unwrap_or(0);
    let class = tool(&["xprop", "-id", id, "WM_CLASS"])
        .map(|text| wm_class(&text))
        .unwrap_or_default();
    if pid == 0 && class.is_empty() {
        return None;
    }
    Some(Focus { pid, class })
}

fn window_title() -> Option<String> {
    tool(&["kdotool", "getactivewindow", "getwindowname"])
        .or_else(|| tool(&["xdotool", "getactivewindow", "getwindowname"]))
        .map(|text| text.trim().to_owned())
        .filter(|title| !title.is_empty())
}

fn process_stem(pid: u32) -> Option<String> {
    if pid == 0 {
        return None;
    }
    if let Ok(exe) = std::fs::read_link(format!("/proc/{pid}/exe")) {
        if let Some(name) = exe.file_name() {
            return Some(name.to_string_lossy().into_owned());
        }
    }
    let comm = std::fs::read_to_string(format!("/proc/{pid}/comm")).ok()?;
    let comm = comm.trim();
    (!comm.is_empty()).then(|| comm.to_owned())
}

/// Runs a desktop tool and returns its stdout, or `None` when it is missing,
/// fails or hangs.
fn tool(args: &[&str]) -> Option<String> {
    let mut child = Command::new(args[0])
        .args(&args[1..])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let deadline = Instant::now() + TOOL_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    return None;
                }
                let output = child.wait_with_output().ok()?;
                return Some(String::from_utf8_lossy(&output.stdout).into_owned());
            }
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(25));
            }
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            Err(_) => return None,
        }
    }
}

/// Steam's app id for a process, read from its environment. Several Source
/// games share one launcher binary, so the process name cannot tell Team
/// Fortress 2 from Half-Life 2; Steam sets `SteamAppId` on everything it
/// launches, which names the game exactly.
fn parse_steam_app_id(environ: &[u8]) -> Option<String> {
    let mut fallback = None;
    for entry in environ.split(|byte| *byte == 0) {
        let Some(split) = entry.iter().position(|byte| *byte == b'=') else {
            continue;
        };
        let name = String::from_utf8_lossy(&entry[..split]);
        if name != "SteamAppId" && name != "SteamGameId" {
            continue;
        }
        let value = String::from_utf8_lossy(&entry[split + 1..])
            .trim()
            .to_owned();
        if value.is_empty() || value == "0" || !value.bytes().all(|byte| byte.is_ascii_digit()) {
            continue;
        }
        if name == "SteamAppId" {
            return Some(value);
        }
        fallback = fallback.or(Some(value));
    }
    fallback
}

/// The app id Steam windows carry in their class (`steam_app_730`, or
/// `steam_app_730.steam_app_730` for Wine windows).
fn steam_app_id_from_class(class: &str) -> Option<String> {
    let rest = class.to_ascii_lowercase();
    let rest = rest.strip_prefix("steam_app_")?;
    let id: String = rest.chars().take_while(char::is_ascii_digit).collect();
    (!id.is_empty()).then_some(id)
}

/// The name Steam itself gives an installed app, from its app manifest.
fn steam_app_name(app_id: &str) -> Option<String> {
    for dir in steam_library_dirs() {
        let manifest = dir.join(format!("appmanifest_{app_id}.acf"));
        if let Ok(text) = std::fs::read_to_string(&manifest) {
            if let Some(name) = acf_name(&text) {
                return Some(name);
            }
        }
    }
    None
}

fn steam_library_dirs() -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Some(data) = std::env::var_os("XDG_DATA_HOME") {
        roots.push(PathBuf::from(data).join("Steam"));
    }
    if let Some(home) = std::env::var_os("HOME") {
        let home = PathBuf::from(home);
        roots.push(home.join(".local/share/Steam"));
        roots.push(home.join(".steam/steam"));
        roots.push(home.join(".steam/root"));
    }
    let mut dirs: Vec<PathBuf> = Vec::new();
    for root in roots {
        let apps = root.join("steamapps");
        if apps.is_dir() && !dirs.contains(&apps) {
            dirs.push(apps.clone());
        }
        // Games on another drive live in a library folder of their own.
        if let Ok(text) = std::fs::read_to_string(apps.join("libraryfolders.vdf")) {
            for path in vdf_paths(&text) {
                let apps = Path::new(&path).join("steamapps");
                if apps.is_dir() && !dirs.contains(&apps) {
                    dirs.push(apps);
                }
            }
        }
    }
    dirs
}

fn acf_name(text: &str) -> Option<String> {
    text.lines()
        .map(str::trim)
        .filter_map(|line| line.strip_prefix("\"name\"").and_then(quoted))
        .find(|name| !name.is_empty())
}

fn vdf_paths(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter_map(|line| line.strip_prefix("\"path\"").and_then(quoted))
        .filter(|path| !path.is_empty())
        .collect()
}

/// The first quoted value in the rest of a `"key"\t\t"value"` line.
fn quoted(text: &str) -> Option<String> {
    let start = text.find('"')? + 1;
    let end = text[start..].find('"')? + start;
    Some(text[start..end].to_owned())
}

/// `WM_CLASS(STRING) = "firefox", "Firefox"` — the second name is the class.
fn wm_class(text: &str) -> String {
    let mut last = String::new();
    let mut rest = text;
    while let Some(start) = rest.find('"') {
        let after = &rest[start + 1..];
        let Some(end) = after.find('"') else {
            break;
        };
        last = after[..end].to_owned();
        rest = &after[end + 1..];
    }
    last
}

fn known_game(class: &str, stem: &str) -> Option<String> {
    let class = class.to_ascii_lowercase();
    // XWayland classes can be namespaced ("wine.cs2").
    let bare = class.rsplit('.').next().unwrap_or_default().to_owned();
    let stem = stem.to_ascii_lowercase();
    KNOWN
        .iter()
        .find(|(needle, _)| {
            [class.as_str(), bare.as_str(), stem.as_str()]
                .iter()
                .any(|candidate| candidate == needle)
        })
        .map(|(_, name)| (*name).to_owned())
}

fn known_title(title: &str) -> Option<String> {
    let title = title.trim().to_ascii_lowercase();
    KNOWN_TITLES
        .iter()
        .find(|(needle, _)| title == *needle)
        .map(|(_, name)| (*name).to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steam_app_id_comes_from_the_environment_and_prefers_the_real_one() {
        let environ = b"PATH=/usr/bin\0SteamGameId=440\0SteamAppId=730\0HOME=/home/u\0";
        assert_eq!(parse_steam_app_id(environ).as_deref(), Some("730"));
        let game_id_only = b"SteamGameId=440\0";
        assert_eq!(parse_steam_app_id(game_id_only).as_deref(), Some("440"));
        assert_eq!(parse_steam_app_id(b"SteamAppId=0\0SteamGameId=0\0"), None);
        assert_eq!(parse_steam_app_id(b"SteamAppId=not-a-number\0"), None);
        assert_eq!(parse_steam_app_id(b"PATH=/usr/bin\0"), None);
    }

    #[test]
    fn steam_windows_carry_their_app_id_in_the_class() {
        assert_eq!(
            steam_app_id_from_class("steam_app_730").as_deref(),
            Some("730")
        );
        assert_eq!(
            steam_app_id_from_class("steam_app_292030.steam_app_292030").as_deref(),
            Some("292030")
        );
        assert_eq!(steam_app_id_from_class("qoder"), None);
        assert_eq!(steam_app_id_from_class("steam_app_"), None);
    }

    #[test]
    fn an_app_manifest_names_its_game() {
        let manifest = "\"AppState\"\n{\n\t\"appid\"\t\t\"292030\"\n\t\"name\"\t\t\"The Witcher 3: Wild Hunt\"\n\t\"installdir\"\t\t\"The Witcher 3\"\n}\n";
        assert_eq!(
            acf_name(manifest).as_deref(),
            Some("The Witcher 3: Wild Hunt")
        );
        assert_eq!(acf_name("\"AppState\"\n{\n\t\"appid\"\t\t\"1\"\n}\n"), None);
    }

    #[test]
    fn library_folders_are_read_from_the_vdf() {
        let vdf = "\"libraryfolders\"\n{\n\t\"0\"\n\t{\n\t\t\"path\"\t\t\"/home/u/.local/share/Steam\"\n\t}\n\t\"1\"\n\t{\n\t\t\"path\"\t\t\"/mnt/games/SteamLibrary\"\n\t}\n}\n";
        assert_eq!(
            vdf_paths(vdf),
            vec!["/home/u/.local/share/Steam", "/mnt/games/SteamLibrary"]
        );
        assert!(vdf_paths("\"libraryfolders\"\n{\n}\n").is_empty());
    }

    #[test]
    fn x11_classes_take_their_second_name() {
        assert_eq!(
            wm_class("WM_CLASS(STRING) = \"firefox\", \"Firefox\""),
            "Firefox"
        );
        assert_eq!(wm_class("WM_CLASS(STRING) = \"cs2\", \"cs2\""), "cs2");
        assert_eq!(wm_class(""), "");
    }

    #[test]
    fn only_known_binaries_are_games() {
        assert_eq!(
            known_game("cs2", "cs2").as_deref(),
            Some("Counter-Strike 2")
        );
        assert_eq!(
            known_game("wine.witcher3.exe", "witcher3.exe").as_deref(),
            Some("The Witcher 3")
        );
        assert_eq!(
            known_game("steam_app_730", "cs2").as_deref(),
            Some("Counter-Strike 2")
        );
        assert_eq!(known_game("qoder", "qoder"), None);
        assert_eq!(known_game("", ""), None);
    }

    #[test]
    fn an_epic_games_fortnite_window_is_a_game() {
        assert_eq!(
            known_game("FortniteClient-Win64-Shipping.exe", "").as_deref(),
            Some("Fortnite")
        );
        assert_eq!(
            known_game("", "FortniteLauncher.exe").as_deref(),
            Some("Fortnite")
        );
        assert_eq!(known_title("Fortnite").as_deref(), Some("Fortnite"));
        assert_eq!(known_title("Fortnite — Epic Games"), None);
        assert_eq!(known_title("Qoder"), None);
    }

    #[test]
    fn a_clip_is_labelled_with_a_game_seen_inside_its_own_window() {
        let window = Duration::from_secs(30);
        let fresh = Sighting {
            name: "Counter-Strike 2".to_owned(),
            aliases: Vec::new(),
            at: Instant::now(),
        };
        assert_eq!(label_for(Some(&fresh), window), "Counter-Strike 2");
        let stale = Sighting {
            name: "Counter-Strike 2".to_owned(),
            aliases: Vec::new(),
            at: Instant::now() - Duration::from_secs(120),
        };
        assert_eq!(label_for(Some(&stale), window), "Desktop");
        assert_eq!(label_for(None, window), "Desktop");
    }
}
