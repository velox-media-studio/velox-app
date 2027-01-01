use gtk4::prelude::*;
use libadwaita as adw;

use crate::player_surface::PlayerSurface;

pub fn build_main_window(app: &adw::Application) -> adw::ApplicationWindow {
    let header = adw::HeaderBar::new();

    let surface = PlayerSurface::new();
    let backend = surface.backend_summary();

    let status = adw::StatusPage::builder()
        .title("Velox")
        .description(format!(
            "Linux native shell (GTK4 + Libadwaita + libmpv gpu-next, backend: {backend})"
        ))
        .build();

    let overlay = gtk4::Overlay::new();
    overlay.set_child(Some(surface.widget()));
    overlay.add_overlay(&status);

    let toolbar_view = adw::ToolbarView::new();
    toolbar_view.add_top_bar(&header);
    toolbar_view.set_content(Some(&overlay));

    adw::ApplicationWindow::builder()
        .application(app)
        .title("Velox")
        .default_width(1280)
        .default_height(800)
        .content(&toolbar_view)
        .build()
}
