mod player_surface;
mod window;

use gtk4::glib;
use libadwaita::prelude::*;

const APP_ID: &str = "io.github.veloxmediastudio.velox";

fn main() -> glib::ExitCode {
    let app = libadwaita::Application::builder()
        .application_id(APP_ID)
        .build();

    app.connect_activate(|app| {
        let win = window::build_main_window(app);
        win.present();
    });

    app.run()
}
