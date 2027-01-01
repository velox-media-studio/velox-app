mod player_engine;
mod player_surface;
mod window;

use gtk4::gio;
use gtk4::glib;
use libadwaita::prelude::*;

const APP_ID: &str = "io.github.veloxmediastudio.velox";
const THEME_CSS: &str = include_str!("../data/style/velox-theme.generated.css");

fn load_theme_css() {
    let provider = gtk4::CssProvider::new();
    provider.load_from_string(THEME_CSS);
    if let Some(display) = gtk4::gdk::Display::default() {
        gtk4::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }
}

fn main() -> glib::ExitCode {
    let app = libadwaita::Application::builder()
        .application_id(APP_ID)
        .flags(gio::ApplicationFlags::HANDLES_OPEN)
        .build();

    app.connect_startup(|_| {
        load_theme_css();
    });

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
