#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod appearance;
mod aria;
mod model;
mod storage;
mod worker;

use eframe::egui;

fn main() -> eframe::Result<()> {
    eframe::run_native(
        "Pinion",
        eframe::NativeOptions {
            viewport: egui::ViewportBuilder::default()
                .with_inner_size([1120.0, 740.0])
                .with_min_inner_size([730.0, 510.0]),
            ..Default::default()
        },
        Box::new(|cc| Ok(Box::new(app::Pinion::new(&cc.egui_ctx)?))),
    )
}
