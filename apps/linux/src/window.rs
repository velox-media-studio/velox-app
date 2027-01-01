use std::rc::Rc;

use gtk4::gdk;
use gtk4::glib;
use gtk4::prelude::*;
use libadwaita as adw;
use velox_player::HdrType;

use crate::player_engine::LinuxPlayerEngine;
use crate::player_surface::PlayerSurface;

pub fn build_main_window(
    app: &adw::Application,
    initial_file: Option<String>,
) -> adw::ApplicationWindow {
    let header = adw::HeaderBar::new();
    let open_button = gtk4::Button::with_label("Open Video");
    header.pack_start(&open_button);

    let hdr_label = gtk4::Label::new(Some("Idle"));
    header.pack_end(&hdr_label);

    let surface = PlayerSurface::new();
    let backend = surface.backend();

    let status = adw::StatusPage::builder()
        .title("Velox")
        .description(format!(
            "Linux native shell (GTK4 + Libadwaita + libmpv gpu-next HDR, backend: {})",
            surface.backend_summary()
        ))
        .build();

    let overlay = gtk4::Overlay::new();
    overlay.set_child(Some(surface.widget()));
    overlay.add_overlay(&status);

    let toolbar_view = adw::ToolbarView::new();
    toolbar_view.add_top_bar(&header);
    toolbar_view.set_content(Some(&overlay));

    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title("Velox")
        .default_width(1280)
        .default_height(800)
        .content(&toolbar_view)
        .build();

    let cache_dir = glib::user_cache_dir().join("velox");
    let _ = std::fs::create_dir_all(&cache_dir);

    let hdr_label_weak = glib::SendWeakRef::from(hdr_label.downgrade());
    let engine = LinuxPlayerEngine::start(backend, None, cache_dir, move |state| {
        let label_text = match state.video.hdr {
            HdrType::DolbyVision => "Dolby Vision",
            HdrType::Hdr10Plus => "HDR10+",
            HdrType::Hdr10 => "HDR10",
            HdrType::Hlg => "HLG",
            HdrType::Sdr => "SDR",
        };
        let label_weak = hdr_label_weak.clone();
        glib::idle_add_once(move || {
            if let Some(label) = label_weak.upgrade() {
                label.set_text(label_text);
            }
        });
    });

    match engine {
        Ok(engine) => {
            let engine = Rc::new(engine);
            if let Some(path) = initial_file {
                if engine.open_local(&path).is_ok() {
                    status.set_visible(false);
                }
            }

            // Keyboard transport controls (Space pause, Left/Right seek 10s).
            let key_controller = gtk4::EventControllerKey::new();
            let engine_keys = Rc::clone(&engine);
            key_controller.connect_key_pressed(move |_, key, _, _| match key {
                gdk::Key::space => {
                    engine_keys.toggle_pause();
                    glib::Propagation::Stop
                }
                gdk::Key::Left => {
                    engine_keys.seek_relative_ms(-10_000);
                    glib::Propagation::Stop
                }
                gdk::Key::Right => {
                    engine_keys.seek_relative_ms(10_000);
                    glib::Propagation::Stop
                }
                _ => glib::Propagation::Proceed,
            });
            window.add_controller(key_controller);

            // Native GTK4 FileDialog to open local video files.
            let win_weak = window.downgrade();
            let status_clone = status.clone();
            let engine_open = Rc::clone(&engine);
            open_button.connect_clicked(move |_| {
                let Some(win) = win_weak.upgrade() else {
                    return;
                };
                let dialog = gtk4::FileDialog::builder().title("Open Video").build();
                let engine_pick = Rc::clone(&engine_open);
                let status_pick = status_clone.clone();
                dialog.open(Some(&win), gtk4::gio::Cancellable::NONE, move |res| {
                    if let Ok(file) = res {
                        if let Some(path) = file.path().and_then(|p| p.to_str().map(str::to_string))
                        {
                            if engine_pick.open_local(&path).is_ok() {
                                status_pick.set_visible(false);
                            }
                        }
                    }
                });
            });

            let engine_close = Rc::clone(&engine);
            window.connect_close_request(move |_| {
                engine_close.shutdown();
                glib::Propagation::Proceed
            });
        }
        Err(err) => {
            status.set_description(Some(&format!("libmpv failed to initialize: {err}")));
        }
    }

    window
}
