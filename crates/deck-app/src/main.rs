//! Display settings window. Runs on the mock backend until U4 connects the
//! macOS backend.

mod model;
mod ui;

use std::time::Instant;

use deck_platform::MockBackend;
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
    let model = model::Model::new(Box::new(MockBackend::new()));
    eframe::run_native(
        "Deck",
        options,
        Box::new(|_cc| Ok(Box::new(DeckApp { model }))),
    )
}
