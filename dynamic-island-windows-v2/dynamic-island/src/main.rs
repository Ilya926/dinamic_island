#![windows_subsystem = "windows"]

mod app;
mod music;
mod notifications;
mod settings;
mod sys;

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("Dynamic Island")
            .with_inner_size([130.0, 40.0])
            .with_position([900.0, 6.0])
            .with_decorations(false)
            .with_transparent(true)
            .with_always_on_top()
            .with_resizable(false)
            .with_taskbar(false),
        ..Default::default()
    };

    eframe::run_native(
        "Dynamic Island",
        options,
        Box::new(|cc| Ok(Box::new(app::IslandApp::new(cc)))),
    )
}
