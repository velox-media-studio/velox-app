mod player_engine;
mod player_surface;
mod window;

use gtk4::gio;
use gtk4::glib;
use libadwaita::prelude::*;

const APP_ID: &str = "io.github.veloxmediastudio.velox";

fn main() -> glib::ExitCode {
    let app = libadwaita::Application::builder()
        .application_id(APP_ID)
        .flags(gio::ApplicationFlags::HANDLES_OPEN)
        .build();

    app.connect_activate(|app| {
        let win = window::build_main_window(app, None);
        win.present();
    });

    app.connect_open(|app, files, _hint| {
        let path = files
            .first()
            .and_then(|f| f.path())
            .and_then(|p| p.to_str().map(str::to_string));
        let win = window::build_main_window(app, path);
        win.present();
    });

    app.run()
}
