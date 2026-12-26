//! Tiny PL/EN translation table for the GUI.

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lang {
    Pl,
    En,
}

impl Lang {
    pub const ALL: [Self; 2] = [Self::Pl, Self::En];

    pub fn native_name(self) -> &'static str {
        match self {
            Lang::Pl => "Polski",
            Lang::En => "English",
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            Lang::Pl => "pl",
            Lang::En => "en",
        }
    }

    pub fn from_code(code: &str) -> Self {
        if code.trim().eq_ignore_ascii_case("pl") {
            Lang::Pl
        } else {
            Lang::En
        }
    }
}

pub fn t(lang: Lang, key: &str) -> &str {
    let pl = lang == Lang::Pl;
    match key {
        "playback_speed" => {
            if pl {
                "Prędkość odtwarzania"
            } else {
                "Playback speed"
            }
        }
        "original_cleanup" => {
            if pl {
                "Oryginalny plik po eksporcie"
            } else {
                "Original file after export"
            }
        }
        "cleanup_ask" => {
            if pl {
                "Pytaj"
            } else {
                "Ask"
            }
        }
        "cleanup_automatic" => {
            if pl {
                "Automatycznie do Kosza"
            } else {
                "Recycle automatically"
            }
        }
        "cleanup_off" => {
            if pl {
                "Wyłączone"
            } else {
                "Off"
            }
        }
        "original_cleanup_title" => {
            if pl {
                "Przenieść oryginał do Kosza?"
            } else {
                "Move original to Recycle Bin?"
            }
        }
        "original_cleanup_prompt" => {
            if pl {
                "Eksportowany klip został zapisany. Możesz teraz przenieść oryginał do Kosza."
            } else {
                "The exported clip has been saved. You can now move the original to the Recycle Bin."
            }
        }
        "keep_original" => {
            if pl {
                "Zachowaj oryginał"
            } else {
                "Keep original"
            }
        }
        "recycle_original" => {
            if pl {
                "Przenieś do Kosza"
            } else {
                "Move to Recycle Bin"
            }
        }
        "original_recycled" => {
            if pl {
                "Klip zapisany. Oryginał przeniesiono do Kosza."
            } else {
                "Clip saved. Original moved to the Recycle Bin."
            }
        }
        "original_cleanup_failed" => {
            if pl {
                "Klip zapisany. Nie udało się przenieść oryginału do Kosza."
            } else {
                "Clip saved. Could not move the original to the Recycle Bin."
            }
        }
        "previous_clip" => {
            if pl {
                "Poprzedni klip"
            } else {
                "Previous clip"
            }
        }
        "next_clip" => {
            if pl {
                "Następny klip"
            } else {
                "Next clip"
            }
        }
        "minimize" => {
            if pl {
                "Minimalizuj"
            } else {
                "Minimize"
            }
        }
        "maximize" => {
            if pl {
                "Maksymalizuj"
            } else {
                "Maximize"
            }
        }
        "restore" => {
            if pl {
                "Przywróć"
            } else {
                "Restore"
            }
        }
        "fullscreen" => {
            if pl {
                "Pełny ekran (F)"
            } else {
                "Fullscreen (F)"
            }
        }
        "exit_fullscreen" => {
            if pl {
                "Wyjdź z pełnego ekranu (F)"
            } else {
                "Exit fullscreen (F)"
            }
        }
        "kb_gallery_navigation" => {
            if pl {
                "Poprzedni / następny klip w podglądzie galerii"
            } else {
                "Previous / next clip in gallery preview"
            }
        }
        "app_title" => "CutGut",
        "tagline" => {
            if pl {
                "Inteligentne przycinanie i kompresja"
            } else {
                "Smart trimming & compression"
            }
        }
        "open" => {
            if pl {
                "Otwórz film"
            } else {
                "Open video"
            }
        }
        "change" => {
            if pl {
                "Zmień film"
            } else {
                "Change video"
            }
        }
        "no_file" => {
            if pl {
                "Nie wybrano filmu"
            } else {
                "No video selected"
            }
        }
        "gallery" => {
            if pl {
                "Galeria"
            } else {
                "Gallery"
            }
        }
        "settings" => {
            if pl {
                "Ustawienia"
            } else {
                "Settings"
            }
        }
        "hide_to_tray_unsupported" => {
            if pl {
                "Ukrywanie do zasobnika wymaga KDE Plasma albo sesji X11"
            } else {
                "Hiding to the tray needs KDE Plasma or an X11 session"
            }
        }
        "play" => {
            if pl {
                "Odtwórz"
            } else {
                "Play"
            }
        }
        "pause" => {
            if pl {
                "Pauza"
            } else {
                "Pause"
            }
        }
        "in" => "IN",
        "out" => "OUT",
        "loop" => {
            if pl {
                "Pętla"
            } else {
                "Loop"
            }
        }
        "snapshot_clipboard" => match lang {
            Lang::Pl => "Zrzut w schowku",
            Lang::En => "Screenshot copied",
        },
        "snapshot" => {
            if pl {
                "Klatka PNG"
            } else {
                "PNG frame"
            }
        }
        "timeline" => {
            if pl {
                "Oś czasu"
            } else {
                "Timeline"
            }
        }
        "export" => {
            if pl {
                "Eksport"
            } else {
                "Export"
            }
        }
        "quality" => {
            if pl {
                "Jakość"
            } else {
                "Quality"
            }
        }
        "profile" => {
            if pl {
                "Profil"
            } else {
                "Profile"
            }
        }
        "framing" => {
            if pl {
                "Kadr"
            } else {
                "Framing"
            }
        }
        "limit" => "Limit",
        "export_size_unit" => {
            if pl {
                "Jednostka rozmiaru"
            } else {
                "Size unit"
            }
        }
        "no_limit" => {
            if pl {
                "Bez limitu"
            } else {
                "No limit"
            }
        }
        "codec" => {
            if pl {
                "Kodek"
            } else {
                "Codec"
            }
        }
        "engine" => {
            if pl {
                "Silnik"
            } else {
                "Engine"
            }
        }
        "format" => "Format",
        "folder" => "Folder",
        "custom" => {
            if pl {
                "Własny"
            } else {
                "Custom"
            }
        }
        "export_btn" => {
            if pl {
                "Eksportuj"
            } else {
                "Export"
            }
        }
        "cancel" => {
            if pl {
                "Anuluj"
            } else {
                "Cancel"
            }
        }
        "select_video" => {
            if pl {
                "Wybierz film, aby rozpocząć"
            } else {
                "Select a video to begin"
            }
        }
        "select_clip" => {
            if pl {
                "Kliknij miniaturę, aby zobaczyć podgląd"
            } else {
                "Click a thumbnail to preview"
            }
        }
        "drop_hint" => {
            if pl {
                "Kliknij „Otwórz film” lub przeciągnij plik tutaj"
            } else {
                "Click “Open video” or drag a file here"
            }
        }
        "ready" => {
            if pl {
                "Gotowy"
            } else {
                "Ready"
            }
        }
        "analyzing" => {
            if pl {
                "Analizowanie…"
            } else {
                "Analyzing…"
            }
        }
        "exporting" => {
            if pl {
                "Eksportowanie…"
            } else {
                "Exporting…"
            }
        }
        "done" => {
            if pl {
                "Gotowe"
            } else {
                "Done"
            }
        }
        "error" => {
            if pl {
                "Błąd"
            } else {
                "Error"
            }
        }
        "original" => {
            if pl {
                "Oryginalny"
            } else {
                "Original"
            }
        }
        "portrait" => {
            if pl {
                "Pionowy 9:16"
            } else {
                "Vertical 9:16"
            }
        }
        "square" => {
            if pl {
                "Kwadrat 1:1"
            } else {
                "Square 1:1"
            }
        }
        "landscape" => {
            if pl {
                "Poziomy 16:9"
            } else {
                "Landscape 16:9"
            }
        }
        "gpu_hq" => "NVENC/AMF · HQ",
        "gpu_fast" => "NVENC/AMF · Fast",
        "cpu_hq" => "CPU · HQ (2-pass)",
        "cpu_fast" => "CPU · Fast",
        "settings_title" => {
            if pl {
                "Ustawienia"
            } else {
                "Settings"
            }
        }
        "settings_search" => {
            if pl {
                "Szukaj w ustawieniach…"
            } else {
                "Search settings…"
            }
        }
        "search_no_pages" => {
            if pl {
                "Brak pasujących stron"
            } else {
                "No matching pages"
            }
        }
        "search_shortcut_one" => {
            if pl {
                "skrót w Skrótach"
            } else {
                "shortcut in Keybinds"
            }
        }
        "search_shortcuts_few" => {
            if pl {
                "skróty w Skrótach"
            } else {
                "shortcuts in Keybinds"
            }
        }
        "search_shortcuts" => {
            if pl {
                "skrótów w Skrótach"
            } else {
                "shortcuts in Keybinds"
            }
        }
        "settings_general" => {
            if pl {
                "Ogólne"
            } else {
                "General"
            }
        }
        "settings_system" => "System",
        "settings_folders" => {
            if pl {
                "Foldery"
            } else {
                "Folders"
            }
        }
        "settings_appearance" => {
            if pl {
                "Wygląd"
            } else {
                "Appearance"
            }
        }
        "settings_playback_export" => {
            if pl {
                "Odtwarzanie i pliki"
            } else {
                "Playback & files"
            }
        }
        "language" => {
            if pl {
                "Język"
            } else {
                "Language"
            }
        }
        "output_dir" => {
            if pl {
                "Folder wynikowy"
            } else {
                "Output folder"
            }
        }
        "output_folder_hint" => {
            if pl {
                "Tutaj trafiają wyeksportowane klipy i zrzuty klatek."
            } else {
                "Exported clips and frame captures are saved here."
            }
        }
        "reset_output_folder" => {
            if pl {
                "Przywróć domyślny folder wynikowy"
            } else {
                "Restore the default output folder"
            }
        }
        "choose" => {
            if pl {
                "Wybierz…"
            } else {
                "Choose…"
            }
        }
        "pause_overlay" => {
            if pl {
                "Krótka ikona pauzy/odtwarzania na podglądzie"
            } else {
                "Brief play/pause icon on preview"
            }
        }
        "pause_overlay_hint" => {
            if pl {
                "Pokaż tymczasową nakładkę po kliknięciu"
            } else {
                "Show temporary overlay on click"
            }
        }
        "pause_on_minimize" => {
            if pl {
                "Wstrzymuj odtwarzanie po zminimalizowaniu okna"
            } else {
                "Pause playback when minimized"
            }
        }
        "pause_on_minimize_hint" => {
            if pl {
                "Oszczędza CPU, gdy aplikacja działa w tle"
            } else {
                "Saves CPU when app is in background"
            }
        }
        "volume" => {
            if pl {
                "Głośność"
            } else {
                "Volume"
            }
        }
        "mute" => {
            if pl {
                "Wycisz"
            } else {
                "Mute"
            }
        }
        "unmute" => {
            if pl {
                "Włącz dźwięk"
            } else {
                "Unmute"
            }
        }
        "gallery_startup" => {
            if pl {
                "Otwieraj galerię przy starcie"
            } else {
                "Open gallery on startup"
            }
        }
        "launch_on_startup" => {
            if pl {
                "Uruchamiaj z systemem (w zasobniku)"
            } else {
                "Launch with Windows (hidden in tray)"
            }
        }
        "gallery_show_output" => {
            if pl {
                "Uwzględniaj folder wynikowy w galerii"
            } else {
                "Include the output folder in the gallery"
            }
        }
        "gallery_dir" => {
            if pl {
                "Foldery galerii"
            } else {
                "Gallery folders"
            }
        }
        "add_folder" => {
            if pl {
                "Dodaj folder"
            } else {
                "Add folder"
            }
        }
        "no_gallery_folders" => {
            if pl {
                "Brak folderów z nagraniami"
            } else {
                "No recording folders"
            }
        }
        "gallery_folder_actions" => {
            if pl {
                "Opcje folderu"
            } else {
                "Folder options"
            }
        }
        "add_default_gallery_folder" => {
            if pl {
                "Dodaj domyślny folder"
            } else {
                "Add the default folder"
            }
        }
        "primary_gallery_folder" => {
            if pl {
                "Folder główny"
            } else {
                "Primary folder"
            }
        }
        "replace_gallery_folder" => {
            if pl {
                "Zmień folder galerii"
            } else {
                "Change gallery folder"
            }
        }
        "move_folder_up" => {
            if pl {
                "Przenieś folder wyżej"
            } else {
                "Move folder up"
            }
        }
        "move_folder_down" => {
            if pl {
                "Przenieś folder niżej"
            } else {
                "Move folder down"
            }
        }
        "folder_missing" => {
            if pl {
                "Ten folder nie istnieje"
            } else {
                "That folder does not exist"
            }
        }
        "open_failed" => {
            if pl {
                "Nie można otworzyć folderu"
            } else {
                "Could not open the folder"
            }
        }
        "gallery_folder_duplicate" => {
            if pl {
                "Ten folder jest już w galerii."
            } else {
                "This folder is already in the gallery."
            }
        }
        "folder_unavailable" => {
            if pl {
                "Folder jest niedostępny."
            } else {
                "This folder is unavailable."
            }
        }
        "remove_folder" => {
            if pl {
                "Usuń folder z galerii"
            } else {
                "Remove folder from gallery"
            }
        }
        "close" => {
            if pl {
                "Zamknij"
            } else {
                "Close"
            }
        }
        "save" => {
            if pl {
                "Zapisz"
            } else {
                "Save"
            }
        }
        "all" => {
            if pl {
                "Wszystkie"
            } else {
                "All"
            }
        }
        "search" => {
            if pl {
                "Szukaj klipu…"
            } else {
                "Search clips…"
            }
        }
        "back" => {
            if pl {
                "Wróć"
            } else {
                "Back"
            }
        }
        "edit" => {
            if pl {
                "Edytuj w CutGut"
            } else {
                "Edit in CutGut"
            }
        }
        "rename" => {
            if pl {
                "Zmień nazwę"
            } else {
                "Rename"
            }
        }
        "delete" => {
            if pl {
                "Usuń"
            } else {
                "Delete"
            }
        }
        "open_folder" => {
            if pl {
                "Otwórz folder"
            } else {
                "Open folder"
            }
        }
        "refresh" => {
            if pl {
                "Odśwież"
            } else {
                "Refresh"
            }
        }
        "choose_folder" => {
            if pl {
                "Zmień folder"
            } else {
                "Change folder"
            }
        }
        "empty" => {
            if pl {
                "Brak klipów w tym folderze"
            } else {
                "No clips in this folder"
            }
        }
        "clips" => {
            if pl {
                "klipów"
            } else {
                "clips"
            }
        }
        "confirm_delete" => {
            if pl {
                "Usunąć ten klip?"
            } else {
                "Delete this clip?"
            }
        }
        "delete_warning" => {
            if pl {
                "Klip trafi do Kosza. Tej operacji nie można cofnąć z aplikacji."
            } else {
                "The clip will go to the Recycle Bin. This cannot be undone from the app."
            }
        }
        "yes" => {
            if pl {
                "Tak, usuń"
            } else {
                "Yes, delete"
            }
        }
        "no" => {
            if pl {
                "Anuluj"
            } else {
                "Cancel"
            }
        }
        "keep_clip" => {
            if pl {
                "Oszczędź tego klipa"
            } else {
                "Save this clip"
            }
        }
        "new_name" => {
            if pl {
                "Nowa nazwa pliku"
            } else {
                "New file name"
            }
        }
        "open_output" => {
            if pl {
                "Otwórz folder wyników"
            } else {
                "Open output folder"
            }
        }
        "loading" => {
            if pl {
                "Wczytywanie…"
            } else {
                "Loading…"
            }
        }
        "no_audio" => {
            if pl {
                "bez audio"
            } else {
                "no audio"
            }
        }
        "exp_audio_tracks" => {
            if pl {
                "Ścieżki dźwiękowe w eksporcie"
            } else {
                "Audio tracks in the export"
            }
        }
        "audio_tracks" => {
            if pl {
                "Ścieżki dźwiękowe"
            } else {
                "Audio tracks"
            }
        }
        "audio_none" => {
            if pl {
                "Żadne"
            } else {
                "None"
            }
        }
        "audio_mode" => {
            if pl {
                "Tryb wyjścia"
            } else {
                "Output mode"
            }
        }
        "audio_mix_one" => {
            if pl {
                "Połącz w jedną ścieżkę"
            } else {
                "Mix into 1 track"
            }
        }
        "audio_keep_separate" => {
            if pl {
                "Zachowaj osobne ścieżki"
            } else {
                "Keep separate tracks"
            }
        }
        "audio_mix_hint" => {
            if pl {
                "Wybrane ścieżki trafią do pliku jako jeden wspólny utwór stereo."
            } else {
                "Selected tracks land in the file as a single shared stereo track."
            }
        }
        "audio_separate_hint" => {
            if pl {
                "Każda wybrana ścieżka zostaje osobnym utworem w pliku wyjściowym (jeśli kontener to wspiera)."
            } else {
                "Each selected track stays a separate track in the output file (if the container supports it)."
            }
        }
        "audio_no_track" => {
            if pl {
                "Brak ścieżki dźwiękowej"
            } else {
                "No audio track"
            }
        }
        "audio_select_all_hint" => {
            if pl {
                "Zaznacz wszystkie ścieżki (pomijając „System output”, gdy są osobne ścieżki aplikacji)"
            } else {
                "Select all tracks (skipping System output when separate app tracks exist)"
            }
        }
        "audio_select_none_hint" => {
            if pl {
                "Odznacz wszystkie ścieżki"
            } else {
                "Deselect all tracks"
            }
        }
        "audio_bitrate_mix" => "{kbps} kbps",
        "audio_bitrate_separate" => {
            if pl {
                "{total} kbps · {per} kbps/ścieżkę"
            } else {
                "{total} kbps · {per} kbps/track"
            }
        }
        "tray_open" => {
            if pl {
                "Otwórz CutGut"
            } else {
                "Open CutGut"
            }
        }
        "tray_save_clip" => {
            if pl {
                "Zapisz klip teraz"
            } else {
                "Save clip now"
            }
        }
        "tray_disable" => {
            if pl {
                "Wyłącz klipy"
            } else {
                "Turn off clips"
            }
        }
        "tray_enable" => {
            if pl {
                "Włącz klipy"
            } else {
                "Turn on clips"
            }
        }
        "tray_exit" => {
            if pl {
                "Zamknij CutGut"
            } else {
                "Exit CutGut"
            }
        }
        "fps" => "FPS",
        "editor" => {
            if pl {
                "Edytor"
            } else {
                "Editor"
            }
        }
        "preview" => {
            if pl {
                "Podgląd"
            } else {
                "Preview"
            }
        }
        "theme_dark_label" => {
            if pl {
                "Ciemny"
            } else {
                "Dark"
            }
        }
        "accent_custom" => {
            if pl {
                "Własny kolor akcentu"
            } else {
                "Custom accent color"
            }
        }
        "accent_hue" => {
            if pl {
                "Odcień"
            } else {
                "Hue"
            }
        }
        "accent_blue" => {
            if pl {
                "Niebieski"
            } else {
                "Blue"
            }
        }
        "accent_orange" => {
            if pl {
                "Pomarańczowy"
            } else {
                "Orange"
            }
        }
        "accent_green" => {
            if pl {
                "Zielony"
            } else {
                "Green"
            }
        }
        "accent_purple" => {
            if pl {
                "Fioletowy"
            } else {
                "Purple"
            }
        }
        "accent_red" => {
            if pl {
                "Czerwony"
            } else {
                "Red"
            }
        }
        "accent_neutral" => {
            if pl {
                "Neutralny"
            } else {
                "Neutral"
            }
        }
        "theme_light_label" => {
            if pl {
                "Jasny"
            } else {
                "Light"
            }
        }
        "favorites" => {
            if pl {
                "Ulubione"
            } else {
                "Favorites"
            }
        }
        "add_favorite" => {
            if pl {
                "Dodaj do ulubionych"
            } else {
                "Add to favorites"
            }
        }
        "updates" => {
            if pl {
                "Aktualizacje"
            } else {
                "Updates"
            }
        }
        "installed_version" => {
            if pl {
                "Zainstalowana wersja"
            } else {
                "Installed version"
            }
        }
        "view_update" => {
            if pl {
                "Pełny changelog"
            } else {
                "Full changelog"
            }
        }
        "current_version" => {
            if pl {
                "Stara"
            } else {
                "Old"
            }
        }
        "new_version" => {
            if pl {
                "Nowa"
            } else {
                "New"
            }
        }
        "check_now" => {
            if pl {
                "Sprawdź teraz"
            } else {
                "Check now"
            }
        }
        "check_updates_startup" => {
            if pl {
                "Sprawdzaj przy starcie"
            } else {
                "Check at startup"
            }
        }
        "update_checking" => {
            if pl {
                "Sprawdzam GitHub…"
            } else {
                "Checking GitHub…"
            }
        }
        "update_current" => {
            if pl {
                "Masz najnowszą wersję."
            } else {
                "You're up to date."
            }
        }
        "update_local_ahead" => {
            if pl {
                "Jesteś na lokalnej wersji developerskiej (nowszej niż GitHub)."
            } else {
                "You're on a local development version (newer than GitHub)."
            }
        }
        "update_not_checked" => {
            if pl {
                "Jeszcze nie sprawdzano."
            } else {
                "Not checked yet."
            }
        }
        "update_ready" => {
            if pl {
                "Sprawdź dostępność aktualizacji"
            } else {
                "Check for updates"
            }
        }
        "update_available" => {
            if pl {
                "Dostępna aktualizacja"
            } else {
                "Update available"
            }
        }
        "available_new_update" => {
            if pl {
                "Dostępna nowa aktualizacja"
            } else {
                "New update available"
            }
        }
        "download_size" => {
            if pl {
                "Rozmiar"
            } else {
                "Size"
            }
        }
        "compared_installed" => {
            if pl {
                "Różnica względem zainstalowanej wersji"
            } else {
                "Change compared with the installed build"
            }
        }
        "download_new_version" => {
            if pl {
                "Pobierz nową wersję"
            } else {
                "Download new version"
            }
        }
        "dont_show_again" => {
            if pl {
                "Nie pokazuj więcej"
            } else {
                "Don't show again"
            }
        }
        "update_failed" => {
            if pl {
                "Nie udało się sprawdzić aktualizacji"
            } else {
                "Could not check for updates"
            }
        }
        "open_release" => {
            if pl {
                "Otwórz stronę wydania"
            } else {
                "Open release page"
            }
        }
        "release_history" => {
            if pl {
                "Historia wydań"
            } else {
                "Release history"
            }
        }
        "release_channel" => {
            if pl {
                "Kanał wydań"
            } else {
                "Release channel"
            }
        }
        "channel_stable" => "Stable",
        "channel_beta" => "Beta",
        "channel_hint" => {
            if pl {
                "Beta pokazuje też wydania testowe"
            } else {
                "Beta also offers pre-releases"
            }
        }
        "download_restart" => {
            if pl {
                "Pobierz i uruchom ponownie"
            } else {
                "Download & restart"
            }
        }
        "download_progress" => {
            if pl {
                "Pobieranie"
            } else {
                "Downloading"
            }
        }
        "tag_latest" => {
            if pl {
                "Najnowsza"
            } else {
                "Latest"
            }
        }
        "tag_installed" => {
            if pl {
                "Zainstalowana"
            } else {
                "Installed"
            }
        }
        "tag_hotfix" => {
            if pl {
                "Poprawka"
            } else {
                "Hotfix"
            }
        }
        "installed_build_running" => {
            if pl {
                "Ta wersja jest teraz uruchomiona"
            } else {
                "This build is running now"
            }
        }
        "all_releases" => {
            if pl {
                "Wszystkie wydania na GitHub"
            } else {
                "All releases on GitHub"
            }
        }
        "whats_new" => {
            if pl {
                "Co nowego?"
            } else {
                "What's new?"
            }
        }
        "no_release_notes" => {
            if pl {
                "To wydanie nie ma opisu."
            } else {
                "This release has no notes."
            }
        }
        "download_update" => {
            if pl {
                "Pobierz aktualizację"
            } else {
                "Download update"
            }
        }
        "downloading_update" => {
            if pl {
                "Pobieranie aktualizacji…"
            } else {
                "Downloading update…"
            }
        }
        "download_hint" => {
            if pl {
                "Plik trafi do folderu Pobrane. Możesz zamknąć to okno."
            } else {
                "The file is saved to Downloads. You can close this window."
            }
        }
        "update_saved" => {
            if pl {
                "Pobrano aktualizację."
            } else {
                "Update downloaded."
            }
        }
        "download_done_hint" => {
            if pl {
                "Zamknij CutGut i uruchom pobrany plik, aby zaktualizować."
            } else {
                "Close CutGut and run the downloaded file to update."
            }
        }
        "download_failed" => {
            if pl {
                "Nie udało się pobrać aktualizacji"
            } else {
                "Could not download the update"
            }
        }
        "show_folder" => {
            if pl {
                "Pokaż folder"
            } else {
                "Show folder"
            }
        }
        "install_update" => {
            if pl {
                "Zainstaluj aktualizację"
            } else {
                "Install update"
            }
        }
        "installer_hint" => {
            if pl {
                "Instalator zastąpi starą wersję i odświeży skrót w menu Start."
            } else {
                "The installer replaces the old version and refreshes the Start menu shortcut."
            }
        }
        "update_later" => {
            if pl {
                "E, zrobię to później"
            } else {
                "Nah, do it later"
            }
        }
        "ffmpeg_required" => {
            if pl {
                "CutGut potrzebuje FFmpeg"
            } else {
                "CutGut needs FFmpeg"
            }
        }
        "ffmpeg_explain" => {
            if pl {
                "FFmpeg czyta klipy i koduje eksporty. Nie jest dołączony do CutGuta. Pobierz oficjalny build Windows (około 120 MB) albo wskaż plik ffmpeg.exe, który już masz."
            } else {
                "FFmpeg reads clips and encodes exports. It is not bundled with CutGut. Download the official Windows build (about 120 MB) or point to an ffmpeg.exe you already have."
            }
        }
        "ffmpeg_explain_unix" => {
            if pl {
                "FFmpeg czyta klipy i koduje eksporty. Nie jest dołączony do CutGuta. Zainstaluj go z pakietów swojej dystrybucji (np. `sudo pacman -S ffmpeg`) albo wskaż folder, w którym leżą pliki ffmpeg i ffprobe."
            } else {
                "FFmpeg reads clips and encodes exports. It is not bundled with CutGut. Install it from your distribution's packages (e.g. `sudo pacman -S ffmpeg`) or point to the folder holding the ffmpeg and ffprobe binaries."
            }
        }
        "ffmpeg_download" => {
            if pl {
                "Pobierz FFmpeg"
            } else {
                "Download FFmpeg"
            }
        }
        "ffmpeg_locate" => {
            if pl {
                "Mam już FFmpeg…"
            } else {
                "I already have it…"
            }
        }
        "ffmpeg_later" => {
            if pl {
                "Później"
            } else {
                "Later"
            }
        }
        "ffmpeg_downloading" => {
            if pl {
                "Pobieranie FFmpeg…"
            } else {
                "Downloading FFmpeg…"
            }
        }
        "ffmpeg_download_hint" => {
            if pl {
                "Około 120 MB. Pliki trafią do folderu konfiguracji CutGuta i będą używane przy kolejnych uruchomieniach."
            } else {
                "About 120 MB. The files go into the CutGut config folder and are reused on later launches."
            }
        }
        "ffmpeg_retry" => {
            if pl {
                "Spróbuj ponownie"
            } else {
                "Try again"
            }
        }
        "install_ffmpeg" => {
            if pl {
                "Zainstaluj FFmpeg…"
            } else {
                "Install FFmpeg…"
            }
        }
        "assign_game" => {
            if pl {
                "Przypisz do gry"
            } else {
                "Assign to game"
            }
        }
        "game_name" => {
            if pl {
                "Gra lub kategoria"
            } else {
                "Game or category"
            }
        }
        "game_name_hint" => {
            if pl {
                "np. Necesse"
            } else {
                "e.g. Necesse"
            }
        }
        "game_icon" => {
            if pl {
                "Ikona"
            } else {
                "Icon"
            }
        }
        "choose_image" => {
            if pl {
                "Wybierz obraz…"
            } else {
                "Choose image…"
            }
        }
        "use_game_name" => {
            if pl {
                "Użyj nazwy"
            } else {
                "Use"
            }
        }
        "use_automatic" => {
            if pl {
                "Użyj automatycznej"
            } else {
                "Use automatic"
            }
        }
        "icon_automatic" => {
            if pl {
                "Automatyczna (grafika, Steam, ikona aplikacji lub inicjał)"
            } else {
                "Automatic (art, Steam, app icon or initial)"
            }
        }
        "auto_icon_note" => {
            if pl {
                "Bez własnej ikony CutGut używa wbudowanej grafiki gry, potem Steam, a następnie ikony aplikacji z Windows. Jeśli nic nie znajdzie, rysuje pierwszą literę w kolorze wyliczonym z nazwy."
            } else {
                "Without a custom icon, CutGut uses built-in game art, then Steam, then the app's Windows icon. If none is found, it draws the first letter in a colour derived from the name."
            }
        }
        "assigned" => {
            if pl {
                "Przypisano"
            } else {
                "Assigned"
            }
        }
        "icon_failed" => {
            if pl {
                "Nie udało się użyć tego obrazu"
            } else {
                "Could not use that image"
            }
        }
        "remove_favorite" => {
            if pl {
                "Usuń z ulubionych"
            } else {
                "Remove from favorites"
            }
        }
        "import_clips" => {
            if pl {
                "Dodaj klipy"
            } else {
                "Add clips"
            }
        }
        "import_hint" => {
            if pl {
                "Wybierz pliki lub przeciągnij je tutaj"
            } else {
                "Choose files or drop them here"
            }
        }
        "cutgut_output" => {
            if pl {
                "Edytowane klipy"
            } else {
                "Edited clips"
            }
        }
        "fav_chip" => "Fav",
        "imported" => {
            if pl {
                "Dodane ręcznie"
            } else {
                "Imported"
            }
        }
        "import_problem" => {
            if pl {
                "Nie można dodać pliku"
            } else {
                "Could not add file"
            }
        }
        "library_problem" => {
            if pl {
                "Nie można zapisać zmian w galerii"
            } else {
                "Could not save gallery changes"
            }
        }
        "no_results" => {
            if pl {
                "Brak pasujących klipów"
            } else {
                "No matching clips"
            }
        }
        "no_favorites" => {
            if pl {
                "Nie masz jeszcze ulubionych klipów"
            } else {
                "No favorite clips yet"
            }
        }
        "media_missing" => {
            if pl {
                "Nie można wczytać podglądu"
            } else {
                "Could not load preview"
            }
        }
        "open_hint" => {
            if pl {
                "Wybierz plik lub przeciągnij go tutaj"
            } else {
                "Choose a file or drop it here"
            }
        }
        "delete_failed" => {
            if pl {
                "Nie można przenieść klipu do Kosza"
            } else {
                "Could not move the clip to the Recycle Bin"
            }
        }
        "rename_failed" => {
            if pl {
                "Nie można zmienić nazwy klipu"
            } else {
                "Could not rename the clip"
            }
        }
        "invalid_name" => {
            if pl {
                "Nazwa zawiera znaki niedozwolone w Windows (< > : \" / \\ | ? *) lub jest nazwą zarezerwowaną"
            } else {
                "The name contains characters Windows does not allow (< > : \" / \\ | ? *) or is a reserved name"
            }
        }
        "media_files" => {
            if pl {
                "Filmy"
            } else {
                "Videos"
            }
        }
        "theme" => {
            if pl {
                "Motyw"
            } else {
                "Theme"
            }
        }
        "shortcuts" => {
            if pl {
                "Spacja: odtwarzanie · I/O: punkty cięcia · strzałki: jedna sekunda · Ctrl+O: otwórz · G: galeria · F: pełny ekran · S: klatka PNG"
            } else {
                "Space: playback · I/O: trim points · arrow keys: one second · Ctrl+O: open · G: gallery · F: fullscreen · S: PNG frame"
            }
        }
        "play_full" => {
            if pl {
                "Odtwórz cały film"
            } else {
                "Play full video"
            }
        }
        "play_trim" => {
            if pl {
                "Obejrzyj przycięte"
            } else {
                "Preview trim"
            }
        }
        "pause_trim" => {
            if pl {
                "Wstrzymaj przycięte"
            } else {
                "Pause trim"
            }
        }
        "filters" => {
            if pl {
                "Filtry galerii"
            } else {
                "Gallery filters"
            }
        }
        "mark_in" => {
            if pl {
                "Ustaw początek cięcia (I)"
            } else {
                "Set trim start (I)"
            }
        }
        "mark_out" => {
            if pl {
                "Ustaw koniec cięcia (O)"
            } else {
                "Set trim end (O)"
            }
        }
        "keybinds" => {
            if pl {
                "Skróty klawiszowe"
            } else {
                "Keybinds"
            }
        }
        "clips_count" => {
            if pl {
                "Liczba klipów"
            } else {
                "Clips"
            }
        }
        "clip_one" => {
            if pl {
                "klip"
            } else {
                "clip"
            }
        }
        "clips_short" => {
            if pl {
                "klipów"
            } else {
                "clips"
            }
        }
        "clips_few" => {
            if pl {
                "klipy"
            } else {
                "clips"
            }
        }
        "total_size" => {
            if pl {
                "Łączny rozmiar"
            } else {
                "Total size"
            }
        }
        "largest_clip" => {
            if pl {
                "Największy klip"
            } else {
                "Largest clip"
            }
        }
        "marked_clips" => {
            if pl {
                "zaznaczone"
            } else {
                "selected"
            }
        }
        "clear_selection" => {
            if pl {
                "Wyczyść zaznaczenie"
            } else {
                "Clear selection"
            }
        }
        "preview_clip" => {
            if pl {
                "Podgląd"
            } else {
                "Preview"
            }
        }
        "edit_clip" => {
            if pl {
                "Edytuj w CutGut"
            } else {
                "Edit in CutGut"
            }
        }
        "copy_path" => {
            if pl {
                "Kopiuj ścieżkę"
            } else {
                "Copy path"
            }
        }
        "copy_file" => {
            if pl {
                "Kopiuj plik"
            } else {
                "Copy file"
            }
        }
        "path_copied" => {
            if pl {
                "Ścieżka skopiowana"
            } else {
                "Path copied"
            }
        }
        "file_copied" => {
            if pl {
                "Plik skopiowany do schowka"
            } else {
                "File copied to the clipboard"
            }
        }
        "copy_failed" => {
            if pl {
                "Nie udało się skopiować pliku"
            } else {
                "Could not copy the file"
            }
        }
        "export_copy" => {
            if pl {
                "Eksportuj i kopiuj do schowka"
            } else {
                "Export & copy to clipboard"
            }
        }
        "export_discord_copy" => {
            if pl {
                "Eksportuj pod Discord (10 MB) i kopiuj"
            } else {
                "Export for Discord (10 MB) & copy"
            }
        }
        "copied_ready_paste" => {
            if pl {
                "Skopiowano — gotowe do wklejenia (Ctrl+V)"
            } else {
                "Copied — ready to paste (Ctrl+V)"
            }
        }
        "discord_exporting" => {
            if pl {
                "Eksportuję klip pod Discord (10 MB)…"
            } else {
                "Exporting clip for Discord (10 MB)…"
            }
        }
        "discord_export_failed" => {
            if pl {
                "Eksport pod Discord nieudany"
            } else {
                "Discord export failed"
            }
        }
        "confirm_delete_many" => {
            if pl {
                "Usunąć te klipy?"
            } else {
                "Delete these clips?"
            }
        }
        "group_by" => {
            if pl {
                "Grupowanie"
            } else {
                "Group by"
            }
        }
        "sort_by" => {
            if pl {
                "Sortuj według"
            } else {
                "Sort by"
            }
        }
        "order_by" => {
            if pl {
                "Kolejność"
            } else {
                "Order by"
            }
        }
        "card_size" => {
            if pl {
                "Wielkość kafelków"
            } else {
                "Tile size"
            }
        }
        "group_game" => {
            if pl {
                "Gra"
            } else {
                "Game"
            }
        }
        "group_folder" => "Folder",
        "group_type" => {
            if pl {
                "Typ pliku"
            } else {
                "File type"
            }
        }
        "group_date" => {
            if pl {
                "Data nagrania"
            } else {
                "Recording date"
            }
        }
        "group_none" => {
            if pl {
                "Bez grupowania"
            } else {
                "No grouping"
            }
        }
        "card_small" => {
            if pl {
                "Małe"
            } else {
                "Small"
            }
        }
        "card_medium" => {
            if pl {
                "Średnie"
            } else {
                "Medium"
            }
        }
        "card_large" => {
            if pl {
                "Duże"
            } else {
                "Large"
            }
        }
        "media_videos" => {
            if pl {
                "Nagrania"
            } else {
                "Videos"
            }
        }
        "media_images" => {
            if pl {
                "Zdjęcia"
            } else {
                "Images"
            }
        }
        "clip_length" => {
            if pl {
                "Długość"
            } else {
                "Length"
            }
        }
        "clip_type" => "Format",
        "file_size" => {
            if pl {
                "Rozmiar"
            } else {
                "Size"
            }
        }
        "duration_label" => {
            if pl {
                "Czas trwania"
            } else {
                "Duration"
            }
        }
        "format_label" => "Format",
        "date_label" => {
            if pl {
                "Data"
            } else {
                "Date"
            }
        }
        "size_label" => {
            if pl {
                "Rozmiar"
            } else {
                "Size"
            }
        }
        "kind_video" => {
            if pl {
                "Wideo"
            } else {
                "Video"
            }
        }
        "kind_image" => {
            if pl {
                "Obraz"
            } else {
                "Image"
            }
        }
        "media_video" => {
            if pl {
                "wideo"
            } else {
                "video"
            }
        }
        "media_image" => {
            if pl {
                "obraz"
            } else {
                "image"
            }
        }
        "share" => {
            if pl {
                "Udział w bibliotece"
            } else {
                "Share of library"
            }
        }
        "storage" => {
            if pl {
                "Miejsce zajmowane przez nagrania"
            } else {
                "Space used by recordings"
            }
        }
        "storage_used" => {
            if pl {
                "zajęte"
            } else {
                "used"
            }
        }
        "storage_available" => {
            if pl {
                "dostępne"
            } else {
                "available"
            }
        }
        "storage_clean_up" => {
            if pl {
                "Wyczyść"
            } else {
                "Clean up"
            }
        }
        "cleanup_title" => {
            if pl {
                "Czyszczenie"
            } else {
                "Clean up"
            }
        }
        "cleanup_hint" => {
            if pl {
                "Zaznaczone klipy trafią do kosza, pamięć podręczna zostanie usunięta."
            } else {
                "Ticked clips go to the Recycle Bin; the cache is deleted."
            }
        }
        "cleanup_cache" => {
            if pl {
                "Pamięć miniatur"
            } else {
                "Thumbnail cache"
            }
        }
        "cleanup_move" => {
            if pl {
                "Przenieś do kosza"
            } else {
                "Move to Recycle Bin"
            }
        }
        "cleanup_frees" => {
            if pl {
                "Zwolni:"
            } else {
                "Frees"
            }
        }
        "cleanup_freed" => {
            if pl {
                "Zwolniono"
            } else {
                "Freed"
            }
        }
        "cleanup_failed" => {
            if pl {
                "Nie udało się usunąć części plików"
            } else {
                "Some files could not be removed"
            }
        }
        "cleanup_empty" => {
            if pl {
                "Nic do wyczyszczenia"
            } else {
                "Nothing to clean up"
            }
        }
        "storage_folder" => {
            if pl {
                "Zarządzaj folderem nagrań"
            } else {
                "Manage storage folder"
            }
        }
        "other" => {
            if pl {
                "Inne"
            } else {
                "Other"
            }
        }
        "kb_play" => {
            if pl {
                "Odtwarzanie / pauza"
            } else {
                "Play / pause"
            }
        }
        "kb_trim" => {
            if pl {
                "Punkt IN / OUT cięcia"
            } else {
                "Set trim IN / OUT"
            }
        }
        "kb_frame_step" => {
            if pl {
                "Klatka w tył / w przód"
            } else {
                "Step one frame back / forward"
            }
        }
        "kb_jump" => {
            if pl {
                "Początek / koniec klipu"
            } else {
                "Start / end of the clip"
            }
        }
        "loading_frames" => {
            if pl {
                "wczytuję klatki {}%"
            } else {
                "loading frames {}%"
            }
        }
        "video_unloaded" => {
            if pl {
                "Film wyładowany z edytora"
            } else {
                "Video unloaded"
            }
        }
        "unload" => {
            if pl {
                "Wyładuj film z edytora"
            } else {
                "Unload video"
            }
        }
        "kb_frame_back" => {
            if pl {
                "Klatka w tył"
            } else {
                "Previous frame"
            }
        }
        "kb_frame_forward" => {
            if pl {
                "Klatka w przód"
            } else {
                "Next frame"
            }
        }
        "kb_zoom_in" => {
            if pl {
                "Przybliż oś czasu"
            } else {
                "Zoom in on the timeline"
            }
        }
        "kb_zoom_out" => {
            if pl {
                "Oddal oś czasu"
            } else {
                "Zoom out of the timeline"
            }
        }
        "kb_zoom" => {
            if pl {
                "Przybliżenie osi czasu"
            } else {
                "Zoom the timeline"
            }
        }
        "zoom_reset" => {
            if pl {
                "Przywróć cały klip"
            } else {
                "Fit the whole clip"
            }
        }
        "kb_step" => {
            if pl {
                "Skok o jedną sekundę"
            } else {
                "Step one second"
            }
        }
        "kb_open" => {
            if pl {
                "Otwórz film"
            } else {
                "Open video"
            }
        }
        "kb_gallery_select" => {
            if pl {
                "Zaznaczanie klipów"
            } else {
                "Select clips"
            }
        }
        "kb_select_all" => {
            if pl {
                "Zaznacz wszystko"
            } else {
                "Select all"
            }
        }
        "kb_gallery" => {
            if pl {
                "Galeria / powrót do edytora"
            } else {
                "Gallery / back to editor"
            }
        }
        "kb_fullscreen" => {
            if pl {
                "Pełny ekran"
            } else {
                "Fullscreen"
            }
        }
        "kb_snapshot" => {
            if pl {
                "Zrzut klatki PNG"
            } else {
                "PNG frame snapshot"
            }
        }
        "kb_import" => {
            if pl {
                "Import klipów w galerii"
            } else {
                "Import clips in the gallery"
            }
        }
        "kb_close" => {
            if pl {
                "Zamknij okno / anuluj"
            } else {
                "Close dialog / cancel"
            }
        }
        "export_failed" => {
            if pl {
                "Eksport nie doszedł do końca"
            } else {
                "The export did not finish"
            }
        }
        "export_failed_hint" => {
            if pl {
                "Poniżej raport ffmpeg i ostatnie wpisy z logu. Plik z logiem zostaje na dysku."
            } else {
                "Below is ffmpeg's report and the tail of the log. The log file stays on disk."
            }
        }
        "copy_report" => {
            if pl {
                "Kopiuj raport"
            } else {
                "Copy report"
            }
        }
        "report_copied" => {
            if pl {
                "Raport skopiowany do schowka"
            } else {
                "Report copied to the clipboard"
            }
        }
        "open_logs" => {
            if pl {
                "Otwórz folder logów"
            } else {
                "Open log folder"
            }
        }
        "codec_desc_av1" => {
            if pl {
                "Najwięcej jakości przy małym rozmiarze"
            } else {
                "Best quality at a small file size"
            }
        }
        "codec_desc_hevc" => {
            if pl {
                "Dobry kompromis jakości i szybkości"
            } else {
                "Good balance of quality and speed"
            }
        }
        "codec_desc_h264" => {
            if pl {
                "Największa kompatybilność"
            } else {
                "Maximum compatibility"
            }
        }
        "codec_hint_h264" => {
            if pl {
                "Przy tym limicie AV1 wygląda najlepiej, HEVC też jest dużo lepszy od H.264"
            } else {
                "At this limit AV1 looks best; HEVC is far ahead of H.264 too"
            }
        }
        "codec_hint_hevc" => {
            if pl {
                "Przy tym limicie AV1 wygląda jeszcze lepiej niż HEVC"
            } else {
                "At this limit AV1 looks even better than HEVC"
            }
        }
        "hdr_tonemapped" => {
            if pl {
                "HDR → SDR: kolory mapowane do bt709"
            } else {
                "HDR → SDR: colours mapped to bt709"
            }
        }
        "hdr_untouched" => {
            if pl {
                "HDR: ta wersja ffmpeg nie ma zscale — kolory mogą wyjść wyprane"
            } else {
                "HDR: this ffmpeg build lacks zscale — colours may come out washed out"
            }
        }
        "limit_capped" => {
            if pl {
                "Limit jest większy, niż ten klip potrzebuje — plik wyjdzie mniejszy"
            } else {
                "The limit is larger than this clip needs — the file will come out smaller"
            }
        }
        "add_watch_folder" => {
            if pl {
                "Dodaj folder obserwowany"
            } else {
                "Add watch folder"
            }
        }
        "folder_browse" => {
            if pl {
                "Przeglądaj"
            } else {
                "Browse"
            }
        }
        "folder_open" => {
            if pl {
                "Otwórz"
            } else {
                "Open"
            }
        }
        "folder_reset" => {
            if pl {
                "Przywróć"
            } else {
                "Reset"
            }
        }
        "folder_ready" => {
            if pl {
                "Folder istnieje"
            } else {
                "Folder exists"
            }
        }
        "folder_empty" => {
            if pl {
                "Brak klipów"
            } else {
                "No clips"
            }
        }
        "primary_short" => {
            if pl {
                "Główny"
            } else {
                "Primary"
            }
        }
        "gallery_show_output_hint" => {
            if pl {
                "Wyeksportowane klipy pojawią się na liście obok nagrań."
            } else {
                "Exported clips show up next to your recordings."
            }
        }
        "press_any_key" => {
            if pl {
                "Naciśnij klawisz..."
            } else {
                "Press any key..."
            }
        }
        "kb_cap_hint" => {
            if pl {
                "Kliknij i naciśnij klawisz, aby zmienić"
            } else {
                "Click, then press a key to change it"
            }
        }
        "press_any_key_cancel" => {
            if pl {
                "Naciśnij klawisz, aby przypisać. Esc anuluje."
            } else {
                "Press a key to bind it. Esc cancels."
            }
        }
        "reset_keybind" => {
            if pl {
                "Przywróć ten skrót"
            } else {
                "Reset this shortcut"
            }
        }
        "reset_all_keybinds" => {
            if pl {
                "Przywróć wszystkie"
            } else {
                "Reset all to defaults"
            }
        }
        "edit_keybinds" => {
            if pl {
                "Edytuj skróty"
            } else {
                "Edit keybinds"
            }
        }
        "keyboard_title" => "Keybinds",
        "keyboard_hint" => {
            if pl {
                "Kliknij klawisz, aby zobaczyć i zmienić jego funkcję — albo wybierz funkcję z listy i naciśnij nowy skrót. Zajęty klawisz zamieni się miejscami."
            } else {
                "Click a key to see and change what it does — or pick a function from the list and press its new shortcut. A taken key swaps places."
            }
        }
        "kb_press_shortcut" => {
            if pl {
                "Naciśnij skrót…"
            } else {
                "Press shortcut…"
            }
        }
        "kb_esc_cancel" => {
            if pl {
                "Esc anuluje"
            } else {
                "Esc cancels"
            }
        }
        "kb_pick_hint" => {
            if pl {
                "Kliknij klawisz, aby go zmienić, albo funkcję z listy — wtedy naciśnij nowy skrót."
            } else {
                "Click a key to change it, or a function from the list — then press its new shortcut."
            }
        }
        "kb_pick_key" => {
            if pl {
                "Kliknij, aby wybrać ten klawisz"
            } else {
                "Click to pick this key"
            }
        }
        "kb_modifier_hint" => {
            if pl {
                "Dodaj ten modyfikator do kombinacji"
            } else {
                "Add this modifier to the combination"
            }
        }
        "kb_esc_hint" => {
            if pl {
                "Esc zamyka tę planszę"
            } else {
                "Esc closes this sheet"
            }
        }
        "kb_no_function" => {
            if pl {
                "Ten klawisz nic nie robi"
            } else {
                "This key does nothing"
            }
        }
        "kb_assign_hint" => {
            if pl {
                "Kliknij funkcję, aby przypisać ją do wybranego klawisza."
            } else {
                "Click a function to give it the selected key."
            }
        }
        "kb_swapped" => {
            if pl {
                "Zamieniono z"
            } else {
                "Swapped with"
            }
        }
        "kb_functions" => {
            if pl {
                "Funkcje"
            } else {
                "Functions"
            }
        }
        "kb_clips" => {
            if pl {
                "Klipy"
            } else {
                "Clips"
            }
        }
        "kb_showing_on" => {
            if pl {
                "Pokazuję skróty klawisza"
            } else {
                "Showing key binds on"
            }
        }
        "kb_show_all" => {
            if pl {
                "Pokaż wszystkie"
            } else {
                "Show all"
            }
        }
        "kb_used_by_one" => {
            if pl {
                "Używany przez 1 skrót"
            } else {
                "Used by 1 key bind"
            }
        }
        "kb_used_by" => {
            if pl {
                "Używany przez {} skrótów"
            } else {
                "Used by {} key binds"
            }
        }
        "kb_unbound" => {
            if pl {
                "Odpięto"
            } else {
                "Unbound"
            }
        }
        "kb_unbind" => "Unbind",
        "kb_show_every_again" => {
            if pl {
                "Kliknij, aby pokazać wszystkie skróty ponownie"
            } else {
                "Click to show every key bind again"
            }
        }
        "kb_show_free" => {
            if pl {
                "Pokaż wolne klawisze"
            } else {
                "Show free keys"
            }
        }
        "kb_duplicate_hint" => {
            if pl {
                "Ten klawisz jest przypisany do więcej niż jednej funkcji."
            } else {
                "This key is assigned to more than one function."
            }
        }
        "kb_clip_unregistrable" => {
            if pl {
                "Tej kombinacji nie da się użyć jako globalnego skrótu klipu — naciśnij inną."
            } else {
                "That combination can't be a global clip hotkey — press another one."
            }
        }
        "output_same_as_source" => {
            if pl {
                "Zapisuj eksporty obok edytowanego klipu"
            } else {
                "Save exports next to the edited clip"
            }
        }
        "output_same_as_source_hint" => {
            if pl {
                "Edytowany klip z NVIDIA/Valorant wyląduje w tym samym folderze, zamiast w folderze eksportów."
            } else {
                "An edited clip from NVIDIA/Valorant lands in the same folder instead of the export folder."
            }
        }
        "recorder_organize_by_app" => {
            if pl {
                "Osobny folder dla każdej gry/aplikacji"
            } else {
                "Separate folder per game/app"
            }
        }
        "recorder_organize_by_app_hint" => {
            if pl {
                "Klipy trafiają do podfolderu z nazwą gry/aplikacji, jak w NVIDIA."
            } else {
                "Clips land in a subfolder named after the game/app, like NVIDIA."
            }
        }
        "kb_act_play" => {
            if pl {
                "Odtwarzanie / pauza"
            } else {
                "Play / pause"
            }
        }
        "kb_act_fullscreen" => {
            if pl {
                "Pełny ekran"
            } else {
                "Fullscreen"
            }
        }
        "kb_act_open" => {
            if pl {
                "Otwórz wideo"
            } else {
                "Open video"
            }
        }
        "kb_act_trim_in" => {
            if pl {
                "Początek cięcia"
            } else {
                "Trim IN"
            }
        }
        "kb_act_trim_out" => {
            if pl {
                "Koniec cięcia"
            } else {
                "Trim OUT"
            }
        }
        "kb_act_step_back" => {
            if pl {
                "Sekunda do tyłu"
            } else {
                "One second back"
            }
        }
        "kb_act_step_forward" => {
            if pl {
                "Sekunda do przodu"
            } else {
                "One second forward"
            }
        }
        "kb_act_frame_back" => {
            if pl {
                "Klatka do tyłu"
            } else {
                "One frame back"
            }
        }
        "kb_act_frame_forward" => {
            if pl {
                "Klatka do przodu"
            } else {
                "One frame forward"
            }
        }
        "kb_act_jump_start" => {
            if pl {
                "Początek klipu"
            } else {
                "Start of clip"
            }
        }
        "kb_act_jump_end" => {
            if pl {
                "Koniec klipu"
            } else {
                "End of clip"
            }
        }
        "kb_act_zoom_in" => {
            if pl {
                "Przybliż"
            } else {
                "Zoom in"
            }
        }
        "kb_act_zoom_out" => {
            if pl {
                "Oddal"
            } else {
                "Zoom out"
            }
        }
        "kb_act_zoom_reset" => {
            if pl {
                "Reset przybliżenia"
            } else {
                "Reset zoom"
            }
        }
        "kb_act_snapshot" => {
            if pl {
                "Klatka PNG"
            } else {
                "PNG frame"
            }
        }
        "kb_act_gallery_back" => {
            if pl {
                "Galeria / edytor"
            } else {
                "Gallery / editor"
            }
        }
        "kb_act_import" => {
            if pl {
                "Importuj klipy"
            } else {
                "Import clips"
            }
        }
        "kb_act_prev" => {
            if pl {
                "Poprzedni klip"
            } else {
                "Previous clip"
            }
        }
        "kb_act_next" => {
            if pl {
                "Następny klip"
            } else {
                "Next clip"
            }
        }
        "kb_act_select_all" => {
            if pl {
                "Zaznacz wszystko"
            } else {
                "Select all"
            }
        }
        "conflicts_with" => {
            if pl {
                "Koliduje z"
            } else {
                "Conflicts with"
            }
        }
        "kb_hint_step" => {
            if pl {
                "Shift + strzałki przewijają o jedną klatkę"
            } else {
                "Shift + arrows step one frame"
            }
        }
        "kb_hint_frame" => {
            if pl {
                "Przecinek i kropka też przewijają o klatkę"
            } else {
                ", and . also step one frame"
            }
        }
        "kb_hint_zoom" => {
            if pl {
                "Ctrl + kółko myszy też przybliża"
            } else {
                "Ctrl + scroll wheel also zooms"
            }
        }
        "kb_hint_gallery_back" => {
            if pl {
                "Esc także wraca do edytora"
            } else {
                "Escape also leaves the gallery"
            }
        }
        "settings_background" => {
            if pl {
                "Tło"
            } else {
                "Background"
            }
        }
        "background_opacity" => {
            if pl {
                "Krycie tła"
            } else {
                "Background opacity"
            }
        }
        "background_blur" => {
            if pl {
                "Rozmycie"
            } else {
                "Blur"
            }
        }
        "settings_accent" => {
            if pl {
                "Kolor akcentu"
            } else {
                "Accent color"
            }
        }
        "search_results" => {
            if pl {
                "Wyniki wyszukiwania"
            } else {
                "Search results"
            }
        }
        "search_no_hits" => {
            if pl {
                "Brak wyników"
            } else {
                "No matching settings"
            }
        }
        "search_hint" => {
            if pl {
                "Spróbuj: zoom, tło, ffmpeg, eksport…"
            } else {
                "Try: zoom, background, ffmpeg, export…"
            }
        }
        "search_clear" => {
            if pl {
                "Wyczyść"
            } else {
                "Clear"
            }
        }
        "recorder_clips" => {
            if pl {
                "Klipy"
            } else {
                "Clips"
            }
        }
        "recorder_enable" => {
            if pl {
                "Włącz klipy (bufor powtórek)"
            } else {
                "Enable clips (replay buffer)"
            }
        }
        "recorder_active" => {
            if pl {
                "Bufor aktywny"
            } else {
                "Buffer active"
            }
        }
        "recorder_off" => {
            if pl {
                "Wyłączone"
            } else {
                "Off"
            }
        }
        "recorder_starting" => {
            if pl {
                "Uruchamianie rejestratora…"
            } else {
                "Starting recorder…"
            }
        }
        "recorder_restarting" => {
            if pl {
                "Restartuję bufor..."
            } else {
                "Restarting replay buffer…"
            }
        }
        "recorder_stopping" => {
            if pl {
                "Zatrzymywanie…"
            } else {
                "Stopping…"
            }
        }
        "recorder_failed" => {
            if pl {
                "Błąd rejestratora"
            } else {
                "Recorder error"
            }
        }
        "recorder_ready" => {
            if pl {
                "Klipy gotowe"
            } else {
                "Clips ready"
            }
        }
        "recorder_clip_saved" => {
            if pl {
                "Klip zapisany w galerii"
            } else {
                "Clip saved to the gallery"
            }
        }
        "recorder_hotkey" => {
            if pl {
                "Skrót klipa"
            } else {
                "Clip hotkey"
            }
        }
        "recorder_hotkey_press" => {
            if pl {
                "Naciśnij klawisze"
            } else {
                "Press keys"
            }
        }
        "recorder_hotkey_bound" => {
            if pl {
                "Skrót aktywny w systemie: {keys} (zmieniony w ustawieniach pulpitu)"
            } else {
                "Active shortcut on this desktop: {keys} (changed in the desktop settings)"
            }
        }
        "recorder_hotkey_unavailable" => {
            if pl {
                "Pulpit nie zarejestrował skrótu — zapisuj klipy z okna CutGut"
            } else {
                "The desktop registered no shortcut — save clips from the CutGut window"
            }
        }
        "recorder_seconds" => {
            if pl {
                "Długość klipa"
            } else {
                "Clip length"
            }
        }
        "recorder_fps" => {
            if pl {
                "FPS nagrania"
            } else {
                "Recording FPS"
            }
        }
        "recorder_monitor" => "Monitor",
        "recorder_monitor_auto" => {
            if pl {
                "Automatycznie"
            } else {
                "Auto"
            }
        }
        "recorder_audio" => "Audio",
        "recorder_audio_apps" => {
            if pl {
                "Każda aplikacja osobno"
            } else {
                "Per application"
            }
        }
        "recorder_audio_system" => {
            if pl {
                "Urządzenie wyjściowe"
            } else {
                "Output device"
            }
        }
        "recorder_audio_both" => {
            if pl {
                "Aplikacje + system (zabezpieczenie)"
            } else {
                "Apps + system safety"
            }
        }
        "recorder_audio_both_hint" => {
            if pl {
                "Osobny utwór dla każdej grającej aplikacji plus pełny miks systemowy — nic, co słychać, nie zostanie pominięte."
            } else {
                "A separate track for every sounding app, plus a full system-mix safety track — nothing you can hear is ever left out."
            }
        }
        "recorder_audio_auto" => {
            if pl {
                "Wykrywaj aplikacje z dźwiękiem"
            } else {
                "Auto-detect sounding apps"
            }
        }
        "recorder_audio_auto_hint" => {
            if pl {
                "Aplikacje grające dźwięk (także w tle) automatycznie dostają własny utwór."
            } else {
                "Apps playing sound (even in the background) automatically get their own track."
            }
        }
        "recorder_audio_threshold" => {
            if pl {
                "Minimalna głośność"
            } else {
                "Minimum volume"
            }
        }
        "recorder_audio_threshold_hint" => {
            if pl {
                "Aplikacje cichsze od tego poziomu liczą się jako bezgłośne i nie dostają własnego utworu."
            } else {
                "Apps quieter than this count as silent and get no track of their own."
            }
        }
        "recorder_audio_include" => {
            if pl {
                "Zawsze nagrywaj"
            } else {
                "Always capture"
            }
        }
        "recorder_audio_include_hint" => {
            if pl {
                "Te aplikacje zawsze dostają własny utwór, gdy trzymają sesję audio."
            } else {
                "These apps always get their own track while they hold an audio session."
            }
        }
        "recorder_audio_exclude" => {
            if pl {
                "Nigdy nie nagrywaj"
            } else {
                "Never capture"
            }
        }
        "recorder_audio_exclude_hint" => {
            if pl {
                "Bez osobnego utworu dla tych aplikacji. Przy włączonym utworze systemowym nadal je w nim słychać."
            } else {
                "No separate track for these apps. With the system safety track on, they are still audible inside it."
            }
        }
        "recorder_audio_add_app" => {
            if pl {
                "Dodaj aplikację"
            } else {
                "Add app"
            }
        }
        "recorder_audio_sounding" => {
            if pl {
                "Teraz gra:"
            } else {
                "Sounding now:"
            }
        }
        "recorder_audio_none_sounding" => {
            if pl {
                "Żadna aplikacja nie gra teraz dźwięku."
            } else {
                "No apps are playing sound right now."
            }
        }
        "recorder_audio_all_listed" => {
            if pl {
                "Wszystkie grające aplikacje są już na listach."
            } else {
                "All sounding apps are already on a list."
            }
        }
        "recorder_audio_add_placeholder" => {
            if pl {
                "Dodaj aplikację..."
            } else {
                "Add app..."
            }
        }
        "recorder_audio_show_sounding" => {
            if pl {
                "Pokaż grające aplikacje"
            } else {
                "Show sounding apps"
            }
        }
        "recorder_audio_no_match" => {
            if pl {
                "Żadne grające aplikacje nie pasują."
            } else {
                "No sounding apps match."
            }
        }
        "recorder_audio_add_to_always" => {
            if pl {
                "Dodaj do listy „Zawsze nagrywaj”"
            } else {
                "Add to Always capture"
            }
        }
        "recorder_audio_add_to_never" => {
            if pl {
                "Dodaj do listy „Nigdy nie nagrywaj”"
            } else {
                "Add to Never capture"
            }
        }
        "recorder_audio_refresh" => {
            if pl {
                "Odśwież pomiar głośności"
            } else {
                "Refresh volume levels"
            }
        }
        "recorder_mic" => {
            if pl {
                "Mikrofon (osobny utwór)"
            } else {
                "Microphone (separate track)"
            }
        }
        "recorder_discord" => {
            if pl {
                "Discord (osobny utwór)"
            } else {
                "Discord (separate track)"
            }
        }
        "recorder_discord_on_never" => {
            if pl {
                "Discord jest na liście „Nigdy nie nagrywaj”, więc osobny utwór dla niego nie powstanie."
            } else {
                "Discord is on the Never capture list, so it will not get a separate track."
            }
        }
        "recorder_encoder" => "Encoder",
        "recorder_encoder_auto" => {
            if pl {
                "Automatycznie (GPU)"
            } else {
                "Auto (GPU)"
            }
        }
        "recorder_encoder_info_auto" => {
            if pl {
                "wybiera automatycznie najlepszy sprzętowy enkoder dla Twojej karty graficznej."
            } else {
                "picks the best hardware encoder for your graphics card automatically."
            }
        }
        "recorder_encoder_info_hw" => {
            if pl {
                "nagrywają przez dedykowane układy GPU, przy minimalnym wpływie na FPS-y w grze."
            } else {
                "record through dedicated GPU chips, with minimal impact on game FPS."
            }
        }
        "recorder_encoder_info_cpu" => {
            if pl {
                "działa na procesorze — unikaj podczas grania: zużywa dużo wydajności."
            } else {
                "runs on your processor — avoid while gaming: it costs a lot of performance."
            }
        }
        "recorder_monitor_follow" => {
            if pl {
                "Podążaj za monitorem aktywnego okna"
            } else {
                "Follow focused window's monitor"
            }
        }
        "recorder_monitor_auto_hint" => {
            if pl {
                "Natywny DXGI i tak tymczasowo przełącza się po ~2 s na kliknięte okno z innego monitora (i wraca do gry po 400 ms), nawet przy wyłączonym klasycznym Follow. Ten przełącznik dodatkowo podąża za oknem nie-gry po 3 s nieprzerwanego pobytu na innym monitorze (tylko legacy ddagrab)."
            } else {
                "Native DXGI still temporarily switches after ~2 s to a clicked window on another monitor (and returns to the game after 400 ms), even with classic Follow off. This switch additionally tracks non-game focus after 3 s continuously on another monitor (legacy ddagrab only)."
            }
        }
        "recorder_only_in_games" => {
            if pl {
                "Nagrywaj tylko w grach"
            } else {
                "Record only in games"
            }
        }
        "recorder_only_in_games_hint" => {
            if pl {
                "Bufor nagrywania uruchamia się dopiero, gdy gra lub aplikacja jest na pierwszym planie — na samym pulpicie przechwytywanie (ddagrab/NVENC) nie działa w ogóle i nie zużywa zasobów."
            } else {
                "The replay buffer starts only once a game or app is in the foreground — on the bare desktop no capture (ddagrab/NVENC) runs at all and nothing is spent on it."
            }
        }
        "recorder_pause_on_idle" => {
            if pl {
                "Pauza nagrywania przy bezczynności"
            } else {
                "Pause recording when idle"
            }
        }
        "recorder_pause_on_idle_hint" => {
            if pl {
                "Po 15 s bez ruchu myszy, klawiszy i dźwięku przechwytywanie samo się wstrzymuje, a karta graficzna przechodzi w stan spoczynku — bufor w RAM zostaje, a nagrywanie wraca natychmiast po wykryciu aktywności. Rozmowy głosowe (np. Discord), dźwięk aplikacji i Twój głos do mikrofonu podtrzymują nagrywanie nawet bez ruchu myszą."
            } else {
                "After 15 s without mouse or keyboard activity and without audio, capture pauses on its own and the GPU drops to idle — the RAM buffer is kept and recording resumes the instant activity returns. Voice calls (e.g. Discord), app audio and your microphone keep recording going, even without touching the mouse."
            }
        }
        "recorder_format" => {
            if pl {
                "Format klipu"
            } else {
                "Clip format"
            }
        }
        "recorder_monitor_unavailable" => {
            if pl {
                "niedostępny"
            } else {
                "unavailable"
            }
        }
        "recorder_format_av1" => {
            if pl {
                "AV1 (mniejsze pliki)"
            } else {
                "AV1 (smaller files)"
            }
        }
        "recorder_format_h264" => {
            if pl {
                "H.264 (większa zgodność)"
            } else {
                "H.264 (better compatibility)"
            }
        }
        "recorder_format_hint" => {
            if pl {
                "AV1 daje mniej więcej połowę rozmiaru klipu przy tej samej jakości."
            } else {
                "AV1 gives roughly half the clip size at the same quality."
            }
        }
        "recorder_container" => {
            if pl {
                "Kontener zapisu klipów"
            } else {
                "Recording container"
            }
        }
        "recorder_container_mkv_hint" => {
            if pl {
                "MKV: odporny na crash/utratę prądu podczas zapisu; lepszy przy wielu ścieżkach audio."
            } else {
                "MKV: crash/power-loss tolerant while recording; better for multiple audio tracks."
            }
        }
        "recorder_container_mp4_hint" => {
            if pl {
                "MP4: szersza kompatybilność z przeglądarkami, starszymi edytorami i bezpośrednim udostępnianiem."
            } else {
                "MP4: broader compatibility with browsers, older editors and direct sharing."
            }
        }
        "preview_audio_tracks" => {
            if pl {
                "Dźwięk"
            } else {
                "Audio"
            }
        }
        "preview_tracks_hint" => {
            if pl {
                "miks zaznaczonych ścieżek"
            } else {
                "mix of checked tracks"
            }
        }
        "preview_tracks_hint_long" => {
            if pl {
                "Podgląd miksuje zaznaczone ścieżki z ich głośnością — tak samo zabrzmi po połączeniu / eksporcie. Podwójne kliknięcie suwaka wraca do 100%."
            } else {
                "The preview mixes the checked tracks at their volumes — the merged/exported clip sounds the same. Double-click a slider to reset it to 100%."
            }
        }
        "preview_gain_reset_hint" => {
            if pl {
                "Podwójne kliknięcie wraca do 100%"
            } else {
                "Double-click resets to 100%"
            }
        }
        "preview_tracks_count" => {
            if pl {
                "{on}/{total} ścieżek"
            } else {
                "{on}/{total} tracks"
            }
        }
        "preview_tracks_count_one" => {
            if pl {
                "{on}/{total} ścieżka"
            } else {
                "{on}/{total} track"
            }
        }
        "tracks_system_double" => {
            if pl {
                "„System output” zawiera już wszystkie aplikacje — łącząc go z utworami aplikacji, ich dźwięk słyszysz podwójnie. Odznacz go albo wyłącz utwory aplikacji."
            } else {
                "System output already contains every app — mixing it with the app tracks plays those sounds twice. Uncheck it, or turn the app tracks off."
            }
        }
        "preview_merge_tracks" => {
            if pl {
                "Połącz ścieżki"
            } else {
                "Merge tracks"
            }
        }
        "preview_merging" => {
            if pl {
                "Łączenie…"
            } else {
                "Merging…"
            }
        }
        "preview_reset_levels" => {
            if pl {
                "Resetuj głośność"
            } else {
                "Reset levels"
            }
        }
        "preview_merge_estimate" => {
            if pl {
                "Po połączeniu ≈ {new} (teraz {old}) — nowy plik obok oryginału."
            } else {
                "After merging ≈ {new} (now {old}) — saved next to the original."
            }
        }
        "preview_merge_estimate_replace" => {
            if pl {
                "Po połączeniu ≈ {new} (teraz {old}) — oryginał zostanie zastąpiony."
            } else {
                "After merging ≈ {new} (now {old}) — the original will be replaced."
            }
        }
        "preview_replace_original" => {
            if pl {
                "Zastąp oryginał (połącz ścieżki audio)"
            } else {
                "Replace original (merge audio tracks)"
            }
        }
        "preview_replace_original_warning" => {
            if pl {
                "Po sprawdzeniu pliku oryginał trafi do kosza. Stracisz osobne regulowanie i wyciszanie ścieżek gry, mikrofonu i aplikacji."
            } else {
                "After validation, the original is moved to the Recycle Bin. You lose separate game, microphone and app track controls and muting."
            }
        }
        "preview_merged_saved" => {
            if pl {
                "Połączony klip zapisany"
            } else {
                "Merged clip saved"
            }
        }
        "preview_merge_failed" => {
            if pl {
                "Nie udało się połączyć ścieżek"
            } else {
                "Could not merge tracks"
            }
        }
        "recorder_bitrate" => {
            if pl {
                "Bitrate wideo"
            } else {
                "Video bitrate"
            }
        }
        "recorder_mic_device" => {
            if pl {
                "Mikrofon"
            } else {
                "Microphone"
            }
        }
        "recorder_mic_default" => {
            if pl {
                "Domyślny mikrofon"
            } else {
                "Default microphone"
            }
        }
        "recorder_mic_refresh" => {
            if pl {
                "Odśwież listę mikrofonów"
            } else {
                "Refresh microphone list"
            }
        }
        "recorder_custom" => {
            if pl {
                "Własna…"
            } else {
                "Custom…"
            }
        }
        "recorder_custom_seconds_hint" => {
            if pl {
                "Wpisz liczbę sekund i potwierdź Enter (5–600)."
            } else {
                "Type the seconds and press Enter (5–600)."
            }
        }
        "recorder_custom_bitrate_hint" => {
            if pl {
                "Wpisz Mb/s i potwierdź Enter (2–80)."
            } else {
                "Type Mb/s and press Enter (2–80)."
            }
        }
        "recorder_clip_size_estimate" => {
            if pl {
                "Szacowany rozmiar klipu: {size} ({seconds} s · wideo {mbps} Mb/s + audio ~{audio})"
            } else {
                "Estimated clip size: {size} ({seconds} s · video {mbps} Mb/s + audio ~{audio})"
            }
        }
        "recorder_group_buffer" => {
            if pl {
                "Bufor"
            } else {
                "Buffer"
            }
        }
        "recorder_capture_backend" => {
            if pl {
                "Backend przechwytywania"
            } else {
                "Capture backend"
            }
        }
        "capture_backend_ddagrab" => {
            if pl {
                "ddagrab (kompatybilność)"
            } else {
                "ddagrab (compat)"
            }
        }
        "capture_backend_dxgi_hw" => "DXGI HW (default)",
        "capture_backend_ddagrab_info" => {
            if pl {
                "ddagrab: standardowe przechwytywanie przez FFmpeg (obsługuje AV1/H.264). Może się restartować przy Alt-Tab w grach Exclusive Fullscreen."
            } else {
                "ddagrab: standard capture through FFmpeg (supports AV1/H.264). May restart on Alt-Tab in Exclusive Fullscreen games."
            }
        }
        "capture_backend_dxgi_hw_info" => {
            if pl {
                "DXGI HW: domyślne przechwytywanie GPU-to-GPU z małym obciążeniem CPU i lepszym odzyskiwaniem po Alt-Tab. Obsługuje H.264 i AV1 (NVENC). Wymaga NVIDIA i FFmpeg SDK. Jeśli start jest niemożliwy, CutGut automatycznie użyje ddagrab."
            } else {
                "DXGI HW: default GPU-to-GPU capture with low CPU overhead and improved Alt-Tab recovery. Supports H.264 and AV1 (NVENC). Requires NVIDIA and FFmpeg SDK. If initialization fails, CutGut automatically falls back to ddagrab."
            }
        }
        "capture_backend_sdk_missing" => {
            if pl {
                "Nie znaleziono FFmpeg SDK."
            } else {
                "FFmpeg SDK not found."
            }
        }
        "recorder_group_audio" => "Audio",
        "recorder_group_video" => {
            if pl {
                "Wideo"
            } else {
                "Video"
            }
        }
        "recorder_clips_dir" => {
            if pl {
                "Folder klipów"
            } else {
                "Clips folder"
            }
        }
        "recorder_clip_now" => {
            if pl {
                "Zapisz klip teraz"
            } else {
                "Save clip now"
            }
        }
        "recorder_restart" => {
            if pl {
                "Restart rejestratora"
            } else {
                "Restart recorder"
            }
        }
        "clip_storage_limit" => {
            if pl {
                "Limit miejsca na folder klipów"
            } else {
                "Clips folder storage limit"
            }
        }
        "clip_storage_limit_off" => {
            if pl {
                "Bez limitu"
            } else {
                "No limit"
            }
        }
        "clip_storage_limit_action" => {
            if pl {
                "Po przekroczeniu limitu"
            } else {
                "When the limit is exceeded"
            }
        }
        "clip_storage_limit_action_warn" => {
            if pl {
                "Pokaż alert"
            } else {
                "Show an alert"
            }
        }
        "clip_storage_limit_action_auto" => {
            if pl {
                "Automatycznie usuwaj najstarsze"
            } else {
                "Automatically delete the oldest"
            }
        }
        "clip_storage_limit_action_warn_hint" => {
            if pl {
                "Po przekroczeniu limitu pojawi się czerwony alert (też w trayu jako powiadomienie, bez przejmowania fokusa gry) z listami największych i najstarszych klipów."
            } else {
                "After the limit is passed, a red alert appears (with a tray notification while hidden or in a game, never stealing focus) listing the largest and oldest clips."
            }
        }
        "clip_storage_limit_action_auto_hint" => {
            if pl {
                "Najstarsze klipy bez gwiazdki zostaną trwale usunięte (wraz z plikiem .cutgut.json), aż zajęte miejsce spadnie poniżej limitu."
            } else {
                "The oldest clips without a star are permanently deleted (with their .cutgut.json sidecar) until usage drops below the limit."
            }
        }
        "clip_storage_limit_usage" => {
            if pl {
                "Folder klipów: {used} z limitu {limit} GB"
            } else {
                "Clips folder: {used} of the {limit} GB limit"
            }
        }
        "clip_storage_limit_budget" => {
            if pl {
                "Budżet miejsca"
            } else {
                "Storage budget"
            }
        }
        "clip_storage_limit_usage_unlimited" => {
            if pl {
                "Folder klipów: {used} GB · bez limitu"
            } else {
                "Clips folder: {used} GB · no limit"
            }
        }
        "storage_limit_title" => {
            if pl {
                "Przekroczono limit miejsca na klipy"
            } else {
                "Clips storage limit exceeded"
            }
        }
        "storage_limit_usage" => {
            if pl {
                "Zajęte {used} z {limit} GB · za dużo o {over}"
            } else {
                "Used {used} of {limit} GB · {over} over the limit"
            }
        }
        "storage_limit_hint" => {
            if pl {
                "Zaznacz klipy i usuń je, aby zwolnić miejsce. Usunięcie jest trwałe (razem z plikiem .cutgut.json)."
            } else {
                "Tick clips and delete them to free space. Deletion is permanent (including the .cutgut.json sidecar)."
            }
        }
        "storage_limit_largest" => {
            if pl {
                "Największe klipy"
            } else {
                "Largest clips"
            }
        }
        "storage_limit_oldest" => {
            if pl {
                "Najstarsze klipy"
            } else {
                "Oldest clips"
            }
        }
        "storage_limit_will_free" => {
            if pl {
                "Zaznaczono: {free} do zwolnienia · pozostanie {left} (limit {limit} GB)"
            } else {
                "Selected: {free} to free · {left} remaining (limit {limit} GB)"
            }
        }
        "storage_limit_delete_selected" => {
            if pl {
                "Usuń zaznaczone"
            } else {
                "Delete selected"
            }
        }
        "storage_limit_ignore" => {
            if pl {
                "Ignoruj"
            } else {
                "Ignore"
            }
        }
        "storage_limit_ignore_hint" => {
            if pl {
                "Alert nie pojawi się do restartu aplikacji ani do wzrostu zajętości o kolejne 5 GB."
            } else {
                "The alert stays hidden until the app restarts or usage grows by another 5 GB."
            }
        }
        "storage_limit_auto_deleted" => {
            if pl {
                "Automatycznie usunięto: {count} {clips} · zwolniono {size}"
            } else {
                "Automatically deleted: {count} {clips} · freed {size}"
            }
        }
        "storage_limit_favorites_block" => {
            if pl {
                "Limit dysku nie może być spełniony bez usuwania ulubionych klipów."
            } else {
                "Storage limit cannot be met without deleting favorite clips."
            }
        }
        "storage_limit_tray_body" => {
            if pl {
                "Zajęte {used} z limitu {limit} GB. Kliknij ikonę, aby otworzyć CutGut."
            } else {
                "Used {used} of {limit} GB. Click the tray icon to open CutGut."
            }
        }
        "storage_limit_delete_failed" => {
            if pl {
                "Nie udało się trwale usunąć klipu (plik może być otwarty)"
            } else {
                "Could not permanently delete the clip (the file may be open)"
            }
        }
        "recorder_hint" => {
            if pl {
                "Zapisuje ostatnie sekundy w buforze (GPU). Skrót zapisuje klip wstecz — trafi do galerii z nazwą gry. Audio gry, Discorda i mikrofonu to osobne utwory: w podglądzie wybierasz, które słychać, a przy eksporcie — które trafią do pliku. AV1 to mniej więcej połowa rozmiaru klipu przy tej samej jakości."
            } else {
                "Keeps the last seconds in a GPU-encoded buffer. The hotkey saves a clip from the past — it lands in the gallery under the game name. Game, Discord and microphone audio are separate tracks: pick what you hear in the preview, and what lands in the file at export. AV1 gives roughly half the clip size at the same quality."
            }
        }
        "update_unsupported" => {
            if pl {
                "Aktualizacje w aplikacji są dostępne tylko na Windowsie. Nowsze wersje zainstalujesz z pakietu lub budując ze źródeł."
            } else {
                "In-app updates are Windows-only. Install newer versions from a package or by building from source."
            }
        }
        "games" => {
            if pl {
                "Gry"
            } else {
                "Games"
            }
        }
        "show_games" => {
            if pl {
                "Pokaż kategorie gier"
            } else {
                "Show game categories"
            }
        }
        "hide_games" => {
            if pl {
                "Ukryj kategorie gier"
            } else {
                "Hide game categories"
            }
        }
        "edit_tags" => {
            if pl {
                "Tagi klipu"
            } else {
                "Clip tags"
            }
        }
        "move_to" => {
            if pl {
                "Przenies do..."
            } else {
                "Move to..."
            }
        }
        "move" => {
            if pl {
                "Przenieś"
            } else {
                "Move"
            }
        }
        "current_folder" => {
            if pl {
                "Bieżący folder"
            } else {
                "Current folder"
            }
        }
        "current_badge" => {
            if pl {
                "BIEŻĄCY"
            } else {
                "CURRENT"
            }
        }
        "select_destination" => {
            if pl {
                "Wybierz miejsce docelowe"
            } else {
                "Select destination"
            }
        }
        "no_tags_yet" => {
            if pl {
                "Brak tagow"
            } else {
                "No tags yet"
            }
        }
        "tag_hint" => {
            if pl {
                "Nowy tag (np. clutch)"
            } else {
                "New tag (e.g. clutch)"
            }
        }
        "add_tag" => {
            if pl {
                "Dodaj"
            } else {
                "Add"
            }
        }
        "remove_tag" => {
            if pl {
                "Usun tag"
            } else {
                "Remove tag"
            }
        }
        "no_folders_yet" => {
            if pl {
                "Brak podfolderow"
            } else {
                "No subfolders yet"
            }
        }
        "new_folder" => {
            if pl {
                "Nowy folder"
            } else {
                "New folder"
            }
        }
        "folder_name_hint" => {
            if pl {
                "Nazwa nowego folderu"
            } else {
                "New folder name"
            }
        }
        "create" => {
            if pl {
                "Utworz"
            } else {
                "Create"
            }
        }
        "moved_clips" => {
            if pl {
                "Przeniesiono {count} klip(ow) do {folder}"
            } else {
                "Moved {count} clip(s) to {folder}"
            }
        }
        "move_failed" => {
            if pl {
                "Nie udalo sie przeniesc klipow"
            } else {
                "Could not move the clips"
            }
        }
        "clear_filters" => {
            if pl {
                "Wyczysc filtry"
            } else {
                "Clear filters"
            }
        }
        "system_storage" => {
            if pl {
                "Magazyn i cache"
            } else {
                "Storage & Cache"
            }
        }
        "system_thumbnail_cache" => {
            if pl {
                "Limit pamięci miniatur"
            } else {
                "Thumbnail disk cache"
            }
        }
        "system_thumbnail_cache_hint" => {
            if pl {
                concat!(
                    "Limit miejsca na dysku dla miniaturek.",
                    "\n\n",
                    "• Mniej = mniej zajętego miejsca, ale starsze miniaturki będą usuwane i generowane od nowa.",
                    "\n",
                    "• Więcej = szybsza galeria bez ponownego ładowania miniaturek."
                )
            } else {
                concat!(
                    "Disk space limit for saved thumbnails.",
                    "\n\n",
                    "• Lower = saves space, but old thumbnails get deleted and rebuilt.",
                    "\n",
                    "• Higher = faster gallery without rebuilding thumbnails."
                )
            }
        }
        "system_cache_measuring" => {
            if pl {
                "Odczyt rozmiaru cache…"
            } else {
                "Measuring cache…"
            }
        }
        "system_clear_cache" => {
            if pl {
                "Wyczyść cache"
            } else {
                "Clear cache"
            }
        }
        "system_clear_cache_hint" => {
            if pl {
                concat!(
                    "Usuwa zapisane miniaturki, żeby zwolnić miejsce.",
                    "\n",
                    "Twoje klipy zostają nietknięte — miniaturki zrobią się na nowo, gdy otworzysz galerię."
                )
            } else {
                concat!(
                    "Deletes saved thumbnails to free up space.",
                    "\n",
                    "Your clips stay safe — thumbnails rebuild when you open the gallery."
                )
            }
        }
        "system_performance" => {
            if pl {
                "Wydajność"
            } else {
                "Performance"
            }
        }
        "system_gpu_budget" => {
            if pl {
                "Budżet tekstur GPU"
            } else {
                "GPU texture budget"
            }
        }
        "system_gpu_budget_hint" => {
            if pl {
                concat!(
                    "Ile pamięci karty graficznej może zająć podgląd miniaturek.",
                    "\n\n",
                    "• Mniej = mniejsze zużycie pamięci, ale miniaturki częściej doczytują się z dysku.",
                    "\n",
                    "• Więcej = płynniejsze przewijanie dużej galerii."
                )
            } else {
                concat!(
                    "How much graphics memory thumbnails can use.",
                    "\n\n",
                    "• Lower = uses less memory, more reloading from disk.",
                    "\n",
                    "• Higher = smoother scrolling in large galleries."
                )
            }
        }
        "system_gallery_workers" => {
            if pl {
                "Wątki galerii"
            } else {
                "Gallery workers"
            }
        }
        "system_gallery_workers_hint" => {
            if pl {
                concat!(
                    "Ile klipów aplikacja ogarnia naraz w tle.",
                    "\n\n",
                    "• Low (1/1) = ciszej i mniej CPU, wolniejsze ładowanie.",
                    "\n",
                    "• Normal (3/2) = dobry balans.",
                    "\n",
                    "• High (6/4) = najszybsze ładowanie, wyższe użycie CPU."
                )
            } else {
                concat!(
                    "How many clips load in the background at once.",
                    "\n\n",
                    "• Low (1/1) = less CPU, slower loading.",
                    "\n",
                    "• Normal (3/2) = balanced default.",
                    "\n",
                    "• High (6/4) = fastest loading, more CPU."
                )
            }
        }
        "system_workers_low" => {
            if pl {
                "Niski"
            } else {
                "Low"
            }
        }
        "system_workers_normal" => {
            if pl {
                "Normalny"
            } else {
                "Normal"
            }
        }
        "system_workers_high" => {
            if pl {
                "Wysoki"
            } else {
                "High"
            }
        }
        "system_diagnostics" => {
            if pl {
                "Diagnostyka"
            } else {
                "Diagnostics"
            }
        }
        "system_log_size" => {
            if pl {
                "Rozmiar folderu logów"
            } else {
                "Log folder size"
            }
        }
        "system_log_measuring" => {
            if pl {
                "Odczyt rozmiaru logów…"
            } else {
                "Measuring logs…"
            }
        }
        "system_open_log_folder" => {
            if pl {
                "Otwórz folder logów"
            } else {
                "Open log folder"
            }
        }
        "system_open_log_folder_hint" => {
            if pl {
                "Otwiera folder z logami błędów (przydatne, gdy zgłaszasz problem)."
            } else {
                "Opens the folder with error logs (useful when reporting bugs)."
            }
        }
        "system_reset" => {
            if pl {
                "Resetuj ustawienia System"
            } else {
                "Reset System settings"
            }
        }
        "system_reset_hint" => {
            if pl {
                concat!(
                    "Przywraca domyślne ustawienia tylko w tej zakładce.",
                    "\n",
                    "Nie usuwa klipów ani innych ustawień."
                )
            } else {
                concat!(
                    "Resets only this tab back to defaults.",
                    "\n",
                    "Does not delete clips or other settings."
                )
            }
        }
        "system_reset_done" => {
            if pl {
                "Ustawienia System przywrócone"
            } else {
                "System settings reset"
            }
        }
        _ => key,
    }
}

/// "1 clip", "2 klipy", "5 klipów", "2 clips" - the one place that knows
/// how the count is inflected in each language.
pub fn clip_count(lang: Lang, count: usize) -> String {
    let key = if count == 1 {
        "clip_one"
    } else if lang == Lang::Pl {
        let last = count % 10;
        let teen = count % 100;
        if (2..=4).contains(&last) && !(12..=14).contains(&teen) {
            "clips_few"
        } else {
            "clips_short"
        }
    } else {
        "clips_short"
    };
    format!("{count} {}", t(lang, key))
}
