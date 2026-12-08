//! Display settings window. Uses this OS's backend, or fake displays with
//! `--mock` or where no backend exists yet.

mod model;
mod ui;

use std::time::Instant;

use eframe::egui;

struct DeckApp {
    model: model::Model,
}

impl eframe::App for DeckApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        ui::draw(ui, &mut self.model, Instant::now());
    }
}

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([640.0, 360.0]),
        ..Default::default()
    };
    let mock = std::env::args().skip(1).any(|a| a == "--mock");
    let (backend, note) = match deck_backends::backend(mock) {
        Ok(backend) => (backend, None),
        Err(error) => (
            deck_backends::backend(true).expect("the mock always starts"),
            Some(format!("Showing fake displays: {error}")),
        ),
    };
    let mut model = model::Model::new(backend);
    if note.is_some() {
        model.message = note;
    }
    eframe::run_native(
        "Deck",
        options,
        Box::new(|_cc| Ok(Box::new(DeckApp { model }))),
    )
}
