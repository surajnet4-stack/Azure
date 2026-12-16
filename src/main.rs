#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod config;
mod discord;
mod format;
mod game;

use eframe::egui;
use std::sync::Arc;

// ring is already compiled in through reqwest and tungstenite. Installing it
// explicitly avoids runtime provider detection surprises.
#[allow(deprecated)]
fn install_crypto_provider() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}

fn main() -> eframe::Result<()> {
    // Make sure rustls has a crypto provider for both HTTPS and the gateway websocket.
    install_crypto_provider();

    // The attached gamepad icon is compiled into the executable, so the window
    // and taskbar icon work even if the exe is moved on its own.
    let icon_image = image::load_from_memory_with_format(
        include_bytes!("../assets/icon-256.png"),
        image::ImageFormat::Png,
    )
    .expect("embedded Azure icon is a valid PNG")
    .to_rgba8();
    let (icon_width, icon_height) = icon_image.dimensions();
    let icon = egui::IconData {
        rgba: icon_image.into_raw(),
        width: icon_width,
        height: icon_height,
    };

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Azure")
            .with_inner_size([1180.0, 760.0])
            .with_min_inner_size([920.0, 560.0])
            .with_icon(Arc::new(icon)),
        ..Default::default()
    };

    eframe::run_native(
        "Azure",
        options,
        Box::new(|cc| Ok(Box::new(app::AzureApp::new(cc)))),
    )
}
