//! Display settings window. Uses this OS's backend, or fake displays with
//! `--mock` or where no backend exists yet.

// Release builds open no console window next to the app on Windows.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod icon;
mod model;
mod tray;
mod ui;

use std::time::{Duration, Instant};

use eframe::egui;

struct DeckApp {
    model: model::Model,
    /// `None` where there is no tray, or adding the icon failed.
    tray: Option<tray::Tray>,
    /// Set by the tray's Quit, so closing is not turned into hiding.
    quitting: bool,
}

impl DeckApp {
    fn show_window(ctx: &egui::Context) {
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    }
}

impl eframe::App for DeckApp {
    /// Runs even while the window is hidden, so the revert countdown, the
    /// display check and the tray keep working.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.model.tick(Instant::now());

        if let Some(tray) = &mut self.tray {
            for action in tray.actions() {
                match action {
                    tray::Action::Restore(name) => {
                        self.model.apply_layout(&name);
                        // The Keep / Revert dialog must be seen to be answered.
                        Self::show_window(ctx);
                    }
                    tray::Action::Show => Self::show_window(ctx),
                    tray::Action::Quit => {
                        self.quitting = true;
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                }
            }
            tray.show(tray::items(&self.model));

            // With a tray, closing the window only hides it.
            if !self.quitting && ctx.input(|i| i.viewport().close_requested()) {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            }
        }

        let wake = if self.model.is_pending() {
            Duration::from_millis(250)
        } else {
            model::CHECK_EVERY
        };
        ctx.request_repaint_after(wake);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        ui::draw(ui, &mut self.model, Instant::now());
    }

    /// Quitting while a change awaits an answer restores the old settings,
    /// as not answering would.
    fn on_exit(&mut self) {
        if self.model.is_pending() {
            self.model.revert();
        }
    }
}

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([640.0, 360.0])
            .with_icon(egui::IconData {
                rgba: icon::rgba(64),
                width: 64,
                height: 64,
            })
            // Matches the desktop entry, so Linux docks show the right icon.
            .with_app_id("deck-app"),
        ..Default::default()
    };
    let mock = std::env::args().skip(1).any(|a| a == "--mock");
    let (backend, mock, mut note) = match deck_backends::backend(mock) {
        Ok(backend) => (backend, mock, None),
        Err(error) => (
            deck_backends::backend(true).expect("the mock always starts"),
            true,
            Some(format!("Showing fake displays: {error}")),
        ),
    };
    // Fake displays save to their own file, apart from real layouts.
    let store = match deck_layouts::Store::default_location(mock) {
        Ok(store) => Some(store),
        Err(error) => {
            note = Some(format!("Layouts are off: {error}"));
            None
        }
    };
    let mut model = model::Model::with_store(backend, store);
    if note.is_some() {
        model.message = note;
    }
    eframe::run_native(
        "Deck",
        options,
        Box::new(|cc| {
            let tray = match tray::Tray::new(&cc.egui_ctx) {
                Ok(tray) => Some(tray),
                Err(error) => {
                    if cfg!(any(windows, target_os = "macos")) {
                        model.message = Some(error);
                    }
                    None
                }
            };
            Ok(Box::new(DeckApp {
                model,
                tray,
                quitting: false,
            }))
        }),
    )
}
