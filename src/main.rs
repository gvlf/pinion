#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod appearance;
mod aria;
mod model;
mod storage;
mod updates;
mod worker;

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use eframe::egui;

fn main() -> eframe::Result<()> {
    let restart = Arc::new(AtomicBool::new(false));
    let requested = restart.clone();
    let executable = std::env::current_exe();
    eframe::run_native(
        "Pinion",
        eframe::NativeOptions {
            viewport: egui::ViewportBuilder::default()
                .with_inner_size([1120.0, 740.0])
                .with_min_inner_size([730.0, 510.0]),
            ..Default::default()
        },
        Box::new(move |cc| Ok(Box::new(app::Pinion::new(&cc.egui_ctx, requested)?))),
    )?;
    if restart.load(Ordering::Relaxed) {
        executable
            .and_then(|path| std::process::Command::new(path).spawn())
            .map_err(|error| eframe::Error::AppCreation(Box::new(error)))?;
    }
    Ok(())
}
