//! Draws the window from a [`Model`]. Only layout lives here.

use std::time::{Duration, Instant};

use deck_core::{Rotation, Setting, Support};
use eframe::egui;

use crate::model::{Model, CHECK_EVERY};

pub fn draw(ui: &mut egui::Ui, model: &mut Model, now: Instant) {
    model.tick(now);

    egui::Panel::left("displays")
        .resizable(false)
        .default_size(220.0)
        .show(ui, |ui| picker(ui, model));
    egui::CentralPanel::default().show(ui, |ui| settings(ui, model));

    if let Some(remaining) = model.countdown(now) {
        confirm_dialog(ui, model, remaining);
        // Keep the countdown moving without input.
        ui.ctx().request_repaint_after(Duration::from_millis(250));
    }
    // Wake up to notice displays being plugged in or out.
    ui.ctx().request_repaint_after(CHECK_EVERY);
}

fn picker(ui: &mut egui::Ui, model: &mut Model) {
    ui.heading("Displays");
    let current = model.selected().map(|d| d.id.clone());
    for (id, label) in model.labels() {
        if ui
            .selectable_label(current.as_ref() == Some(&id), label)
            .clicked()
        {
            model.select(&id);
        }
    }
    ui.separator();
    if ui.button("Refresh").clicked() {
        model.reload();
    }
    if model.has_layouts() {
        ui.separator();
        layouts(ui, model);
    }
}

/// Saved layouts: restore or delete each, and save the current settings.
fn layouts(ui: &mut egui::Ui, model: &mut Model) {
    ui.heading("Layouts");
    let names: Vec<String> = model.layouts().iter().map(|l| l.name.clone()).collect();
    if names.is_empty() {
        ui.weak("None saved yet.");
    }
    for name in names {
        ui.horizontal(|ui| {
            ui.label(&name);
            if ui
                .add_enabled(!model.is_pending(), egui::Button::new("Restore"))
                .on_hover_text("Apply this layout, with time to keep or revert it")
                .clicked()
            {
                model.apply_layout(&name);
            }
            if ui.button("Delete").clicked() {
                model.delete_layout(&name);
            }
        });
    }
    ui.add_space(4.0);
    let label = ui.label("Save current settings as").id;
    ui.horizontal(|ui| {
        let field = ui
            .add(
                egui::TextEdit::singleline(&mut model.layout_name)
                    .hint_text("Layout name")
                    .desired_width(120.0),
            )
            .labelled_by(label);
        let ready = !model.layout_name.trim().is_empty();
        let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        if ui.add_enabled(ready, egui::Button::new("Save")).clicked() || (ready && enter) {
            model.save_layout();
        }
    });
}

fn settings(ui: &mut egui::Ui, model: &mut Model) {
    let Some(display) = model.selected() else {
        ui.label("No displays found.");
        message(ui, model);
        return;
    };
    ui.heading(display.name.clone());
    let Some(draft) = model.draft() else {
        ui.label("This display reports no current mode.");
        return;
    };
    let caps = model.capabilities();

    egui::Grid::new("settings")
        .num_columns(2)
        .spacing([12.0, 8.0])
        .show(ui, |ui| {
            row(
                ui,
                "Resolution",
                caps.get(Setting::Resolution),
                |ui, label| {
                    let resolutions = model.resolutions();
                    let text = |(w, h): (usize, usize)| format!("{w} × {h}");
                    let mut chosen = (draft.width, draft.height);
                    combo(ui, label, text(chosen), |ui| {
                        for r in resolutions {
                            ui.selectable_value(&mut chosen, r, text(r));
                        }
                    });
                    if chosen != (draft.width, draft.height) {
                        model.set_resolution(chosen);
                    }
                },
            );
            row(ui, "Scale", caps.get(Setting::Scale), |ui, label| {
                let scales = model.scales();
                let recommended = model.recommended_scale();
                let percent = model.has_desktop_scale();
                let text = |s: f64| {
                    // Windows shows its desktop scale as a percentage.
                    let value = if percent {
                        percent_text(s)
                    } else {
                        scale_text(s)
                    };
                    if recommended == Some(s) {
                        format!("{value} (recommended)")
                    } else {
                        value
                    }
                };
                let current = model.draft_scale().unwrap_or(draft.scale());
                let mut chosen = current;
                combo(ui, label, text(chosen), |ui| {
                    for s in scales {
                        ui.selectable_value(&mut chosen, s, text(s));
                    }
                });
                if chosen != current {
                    model.set_scale(chosen);
                }
            });
            row(
                ui,
                "Refresh rate",
                caps.get(Setting::RefreshRate),
                |ui, label| {
                    let rates = model.refresh_rates();
                    let mut chosen = draft.refresh_hz;
                    combo(ui, label, hz_text(chosen), |ui| {
                        for hz in rates {
                            ui.selectable_value(&mut chosen, hz, hz_text(hz));
                        }
                    });
                    if chosen != draft.refresh_hz {
                        model.set_refresh(chosen);
                    }
                },
            );
            row(ui, "Rotation", caps.get(Setting::Rotation), |ui, label| {
                let rotations = model.rotations();
                let mut chosen = model.draft_rotation();
                combo(ui, label, rotation_text(chosen), |ui| {
                    for r in rotations {
                        ui.selectable_value(&mut chosen, r, rotation_text(r));
                    }
                });
                if chosen != model.draft_rotation() {
                    model.set_rotation(chosen);
                }
            });
            let profiles = model.color_profiles();
            let support = if profiles.is_empty() {
                Support::Unavailable
            } else {
                caps.get(Setting::ColorProfile)
            };
            row(ui, "Colour profile", support, |ui, label| {
                let current = model.draft_color_profile().unwrap_or_default().to_string();
                let name = |id: &str| {
                    profiles
                        .iter()
                        .find(|p| p.id == id)
                        .map_or(id.to_string(), |p| p.name.clone())
                };
                let mut chosen = current.clone();
                combo(ui, label, name(&chosen), |ui| {
                    for p in &profiles {
                        ui.selectable_value(&mut chosen, p.id.clone(), &p.name)
                            .on_hover_text(&p.id);
                    }
                });
                if chosen != current {
                    model.set_color_profile(&chosen);
                }
            });
        });

    if caps.available().next().is_none() {
        ui.label("This display's settings cannot be changed yet.");
    }

    ui.add_space(12.0);
    ui.horizontal(|ui| {
        let dirty = model.is_dirty();
        if ui.add_enabled(dirty, egui::Button::new("Apply")).clicked() {
            model.apply();
        }
        if ui
            .add_enabled(dirty, egui::Button::new("Discard"))
            .clicked()
        {
            model.discard();
        }
    });
    message(ui, model);
}

/// One labelled setting. Unavailable settings are left out entirely.
/// `add` receives the label's id so the control can name itself after it.
fn row(
    ui: &mut egui::Ui,
    label: &str,
    support: Support,
    add: impl FnOnce(&mut egui::Ui, egui::Id),
) {
    if !support.is_available() {
        return;
    }
    let label_id = ui.label(label).id;
    ui.horizontal(|ui| {
        add(ui, label_id);
        if support == Support::Unofficial {
            ui.weak("unofficial")
                .on_hover_text("Uses an undocumented OS interface that may change.");
        }
    });
    ui.end_row();
}

fn combo(ui: &mut egui::Ui, label: egui::Id, selected: String, items: impl FnOnce(&mut egui::Ui)) {
    egui::ComboBox::from_id_salt(label)
        .selected_text(selected)
        .show_ui(ui, items)
        .response
        .labelled_by(label);
}

fn message(ui: &mut egui::Ui, model: &Model) {
    if let Some(text) = &model.message {
        ui.add_space(8.0);
        ui.label(text);
    }
}

fn confirm_dialog(ui: &mut egui::Ui, model: &mut Model, remaining: Duration) {
    egui::Modal::new(egui::Id::unique("confirm")).show(ui.ctx(), |ui| {
        ui.heading("Keep these display settings?");
        if model.is_reverting() {
            ui.label("Restoring the previous settings failed; trying again.");
            if let Some(text) = &model.message {
                ui.weak(text);
            }
        } else {
            ui.label(format!(
                "Reverting in {} seconds.",
                remaining.as_secs_f64().ceil() as u64
            ));
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui.button("Keep changes").clicked() {
                model.keep();
            }
            if ui.button("Revert").clicked() {
                model.revert();
            }
        });
    });
}

fn trim(value: f64) -> String {
    let text = format!("{value:.2}");
    text.trim_end_matches('0').trim_end_matches('.').to_string()
}

fn scale_text(scale: f64) -> String {
    format!("{}×", trim(scale))
}

fn percent_text(scale: f64) -> String {
    format!("{} %", (scale * 100.0).round())
}

fn rotation_text(rotation: Rotation) -> String {
    format!("{}°", rotation.degrees())
}

fn hz_text(hz: f64) -> String {
    if hz == 0.0 {
        "Default".into()
    } else {
        format!("{} Hz", trim(hz))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use deck_platform::MockBackend;
    use egui_kittest::{kittest::Queryable, Harness};

    fn harness() -> Harness<'static, Model> {
        Harness::new_ui_state(
            |ui, model: &mut Model| draw(ui, model, Instant::now()),
            Model::new(Box::new(MockBackend::new())),
        )
    }

    #[test]
    fn clicking_a_name_selects_that_display() {
        let mut harness = harness();
        harness.get_by_label("Mock 27\" 4K").click();
        harness.run();
        assert_eq!(harness.state().selected().unwrap().name, "Mock 27\" 4K");
        // Rotation is unofficial on the mock monitor, so it is shown too.
        harness.get_by_label("Resolution");
        harness.get_by_label("Refresh rate");
        harness.get_by_label("Rotation");
        harness.get_by_label("Colour profile");
    }

    #[test]
    fn apply_shows_dialog_and_keep_closes_it() {
        let mut harness = harness();
        harness.state_mut().set_resolution((1800, 1169));
        harness.run();
        harness.get_by_label("Apply").click();
        harness.run();
        harness.get_by_label("Keep these display settings?");
        harness.get_by_label("Keep changes").click();
        harness.run();
        assert!(harness.state().countdown(Instant::now()).is_none());
        assert_eq!(harness.state().message.as_deref(), Some("Changes kept."));
    }

    #[test]
    fn layouts_save_and_restore_from_the_window() {
        let dir = std::env::temp_dir().join(format!("deck-app-ui-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = deck_layouts::Store::new(dir.join("layouts.json"));
        let model = Model::with_store(Box::new(MockBackend::new()), Some(store));
        let mut harness = Harness::new_ui_state(
            |ui, model: &mut Model| draw(ui, model, Instant::now()),
            model,
        );
        harness.get_by_label("None saved yet.");
        harness.get_by_label("Save current settings as").click();
        harness.state_mut().layout_name = "Desk".into();
        harness.run();
        harness.get_by_label("Save").click();
        harness.run();
        assert_eq!(harness.state().layouts().len(), 1);
        harness.get_by_label("Desk");

        // Restoring the settings the displays already have changes nothing.
        harness.get_by_label("Restore").click();
        harness.run();
        assert!(!harness.state().is_pending());
        assert!(harness
            .state()
            .message
            .as_deref()
            .unwrap()
            .contains("already match"));

        harness.get_by_label("Delete").click();
        harness.run();
        assert!(harness.state().layouts().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn number_formatting() {
        assert_eq!(scale_text(2.0), "2×");
        assert_eq!(scale_text(1.5), "1.5×");
        assert_eq!(percent_text(1.25), "125 %");
        assert_eq!(hz_text(59.94), "59.94 Hz");
        assert_eq!(hz_text(60.0), "60 Hz");
        assert_eq!(hz_text(0.0), "Default");
    }
}
