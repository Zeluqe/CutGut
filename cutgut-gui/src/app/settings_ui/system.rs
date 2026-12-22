//! System preferences: disk/GPU budgets, gallery workers and diagnostics.

use std::path::Path;
use std::time::Duration;

use super::general::open_settings_folder;
use super::*;
use crate::app::ToastKind;
use crate::settings::{
    GalleryWorkerProfile, SystemSettings, GPU_TEXTURE_BUDGET_LIMITS_MIB, THUMB_CACHE_LIMITS_MIB,
};

impl CutGutApp {
    /// Polls background diagnostics even when the Settings sheet is closed.
    /// Filesystem scans never run in this method; they run on worker threads.
    pub(crate) fn poll_system_settings(&mut self, ctx: &egui::Context) {
        self.gallery.poll_cache_maintenance(ctx);
        let result = self.system_log_usage_rx.as_ref().map(|rx| rx.try_recv());
        let Some(result) = result else {
            return;
        };
        match result {
            Ok(size) => {
                self.system_log_usage = Some(size);
                self.system_log_usage_rx = None;
                ctx.request_repaint();
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(60));
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.system_log_usage_rx = None;
            }
        }
    }

    fn request_system_log_usage(&mut self, ctx: &egui::Context) {
        if self.system_log_usage_rx.is_some() {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        self.system_log_usage_rx = Some(rx);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let size = directory_size(&crate::log::directory());
            let _ = tx.send(size);
            ctx.request_repaint();
        });
    }

    pub(super) fn system_settings(&mut self, ui: &mut egui::Ui, lang: Lang) -> bool {
        if self.system_cache_refresh {
            self.gallery.request_thumbnail_cache_measure();
            self.system_cache_refresh = false;
        }
        if self.system_log_refresh {
            self.request_system_log_usage(ui.ctx());
            self.system_log_refresh = false;
        }

        let palette = Palette::get(ui);
        let card = settings_card(palette);
        let flash = self.search_flash;
        let mut system = self.settings.system;
        let mut clear_cache = false;
        let mut open_logs = false;
        let mut reset = false;

        glass_card_key(ui, card, "system_storage", flash, |ui| {
            ui.set_min_width(ui.available_width());
            section_heading(ui, t(lang, "system_storage"));
            ui.add_space(8.0);
            settings_row_info(
                ui,
                t(lang, "system_thumbnail_cache"),
                t(lang, "system_thumbnail_cache_hint"),
                |ui| {
                    let current = format!("{} MiB", system.thumbnail_cache_mib);
                    let width = ui.available_width().min(150.0);
                    widgets::settings_combo(ui, "system_thumbnail_cache", &current, width, |ui| {
                        for limit in THUMB_CACHE_LIMITS_MIB {
                            let selected = system.thumbnail_cache_mib == limit;
                            if widgets::menu_row_sized(
                                ui,
                                None,
                                &format!("{limit} MiB"),
                                selected,
                                None,
                                22.0,
                                7.0,
                            )
                            .clicked()
                                && !selected
                            {
                                system.thumbnail_cache_mib = limit;
                            }
                        }
                    });
                },
            );
            let usage = match self.gallery.thumbnail_cache_usage() {
                Some(bytes) => {
                    format!("{} / {} MiB", format_mib(bytes), system.thumbnail_cache_mib)
                }
                None => t(lang, "system_cache_measuring").to_owned(),
            };
            ui.label(RichText::new(usage).size(11.0).color(palette.muted));
            ui.add_space(6.0);
            settings_row_info(
                ui,
                t(lang, "system_clear_cache"),
                t(lang, "system_clear_cache_hint"),
                |ui| {
                    let busy = self.gallery.cache_maintenance_running();
                    ui.add_enabled_ui(!busy, |ui| {
                        if widgets::icon_button(
                            ui,
                            Icon::Trash,
                            t(lang, "system_clear_cache"),
                            BtnKind::GlassActionDanger,
                            0.0,
                        )
                        .clicked()
                        {
                            clear_cache = true;
                        }
                    });
                },
            );
        });

        ui.add_space(CARD_GAP);
        glass_card_key(ui, card, "system_performance", flash, |ui| {
            ui.set_min_width(ui.available_width());
            section_heading(ui, t(lang, "system_performance"));
            ui.add_space(8.0);
            settings_row_info(
                ui,
                t(lang, "system_gpu_budget"),
                t(lang, "system_gpu_budget_hint"),
                |ui| {
                    let current = format!("{} MiB", system.gpu_texture_budget_mib);
                    let width = ui.available_width().min(150.0);
                    widgets::settings_combo(
                        ui,
                        "system_gpu_texture_budget",
                        &current,
                        width,
                        |ui| {
                            for budget in GPU_TEXTURE_BUDGET_LIMITS_MIB {
                                let selected = system.gpu_texture_budget_mib == budget;
                                if widgets::menu_row_sized(
                                    ui,
                                    None,
                                    &format!("{budget} MiB"),
                                    selected,
                                    None,
                                    22.0,
                                    7.0,
                                )
                                .clicked()
                                    && !selected
                                {
                                    system.gpu_texture_budget_mib = budget;
                                }
                            }
                        },
                    );
                },
            );
            ui.add_space(6.0);
            settings_row_info(
                ui,
                t(lang, "system_gallery_workers"),
                t(lang, "system_gallery_workers_hint"),
                |ui| {
                    let current = t(lang, system.gallery_workers.label_key());
                    let width = ui.available_width().min(150.0);
                    widgets::settings_combo(ui, "system_gallery_workers", current, width, |ui| {
                        for profile in [
                            GalleryWorkerProfile::Low,
                            GalleryWorkerProfile::Normal,
                            GalleryWorkerProfile::High,
                        ] {
                            let selected = system.gallery_workers == profile;
                            if widgets::menu_row_sized(
                                ui,
                                None,
                                t(lang, profile.label_key()),
                                selected,
                                None,
                                22.0,
                                7.0,
                            )
                            .clicked()
                                && !selected
                            {
                                system.gallery_workers = profile;
                            }
                        }
                    });
                },
            );
        });

        ui.add_space(CARD_GAP);
        glass_card_key(ui, card, "system_diagnostics", flash, |ui| {
            ui.set_min_width(ui.available_width());
            section_heading(ui, t(lang, "system_diagnostics"));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.label(t(lang, "system_log_size"));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let text = self.system_log_usage.map_or_else(
                        || t(lang, "system_log_measuring").to_owned(),
                        |bytes| format!("{} MiB", format_mib(bytes)),
                    );
                    ui.label(RichText::new(text).size(11.5).color(palette.muted));
                });
            });
            ui.add_space(6.0);
            settings_row_info(
                ui,
                t(lang, "system_open_log_folder"),
                t(lang, "system_open_log_folder_hint"),
                |ui| {
                    if widgets::icon_button(
                        ui,
                        Icon::Folder,
                        t(lang, "system_open_log_folder"),
                        BtnKind::PlainSecondary,
                        0.0,
                    )
                    .clicked()
                    {
                        open_logs = true;
                    }
                },
            );
            ui.add_space(6.0);
            settings_row_info(
                ui,
                t(lang, "system_reset"),
                t(lang, "system_reset_hint"),
                |ui| {
                    if widgets::icon_button(
                        ui,
                        Icon::Refresh,
                        t(lang, "system_reset"),
                        BtnKind::PlainSecondary,
                        0.0,
                    )
                    .clicked()
                    {
                        reset = true;
                    }
                },
            );
        });

        if reset {
            system = SystemSettings::default();
        }
        let changed = system != self.settings.system;
        if changed {
            self.settings.system = system;
            self.gallery.set_system_settings(system);
        }
        if clear_cache {
            self.gallery.clear_thumbnail_cache();
        }
        if open_logs {
            let directory = crate::log::directory();
            let _ = std::fs::create_dir_all(&directory);
            if let Some(message) = open_settings_folder(&directory.to_string_lossy(), lang) {
                self.show_toast_kind(ToastKind::Error, message);
            }
        }
        if reset {
            self.show_toast_kind(ToastKind::Success, t(lang, "system_reset_done"));
        }
        changed
    }
}

fn format_mib(bytes: u64) -> String {
    let value = bytes as f64 / (1024.0 * 1024.0);
    if value >= 100.0 || (value - value.round()).abs() < 0.05 {
        format!("{value:.0}")
    } else {
        format!("{value:.1}")
    }
}

fn directory_size(path: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(path) else {
        return 0;
    };
    entries.flatten().fold(0_u64, |total, entry| {
        let Ok(file_type) = entry.file_type() else {
            return total;
        };
        if file_type.is_dir() {
            total.saturating_add(directory_size(&entry.path()))
        } else if file_type.is_file() {
            total.saturating_add(entry.metadata().map(|meta| meta.len()).unwrap_or(0))
        } else {
            total
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mib_labels_are_compact_and_stable() {
        assert_eq!(format_mib(512 * 1024 * 1024), "512");
        assert_eq!(format_mib(286 * 1024 * 1024), "286");
        assert_eq!(format_mib(3 * 1024 * 1024 / 2), "1.5");
    }

    #[test]
    fn directory_size_includes_nested_files_but_not_directories() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("one.log"), vec![0; 11]).unwrap();
        let nested = dir.path().join("nested");
        std::fs::create_dir(&nested).unwrap();
        std::fs::write(nested.join("two.log"), vec![0; 7]).unwrap();
        assert_eq!(directory_size(dir.path()), 18);
    }
}
