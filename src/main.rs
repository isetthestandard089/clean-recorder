#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
// The sample data needs only a part of the program.
#![cfg_attr(feature = "sample", allow(dead_code))]

mod background;
mod model;
mod platform;
mod theme;
mod ui;
mod wallpaper;

fn main() -> eframe::Result {
    platform::startup();
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png")).expect("valid icon");
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title(model::APP_NAME)
            .with_icon(icon)
            .with_inner_size([1360.0, 880.0])
            .with_min_inner_size([1060.0, 700.0]),
        centered: true,
        event_loop_builder: platform::event_loop(),
        ..Default::default()
    };
    eframe::run_native(model::APP_NAME, options, Box::new(|cc| Ok(Box::new(ui::App::new(cc)))))
}
