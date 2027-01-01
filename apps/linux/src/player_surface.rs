use gtk4::gdk;
use gtk4::prelude::*;

/// Display backend used to mount libmpv's `vo=gpu-next` output without falling
/// back to the legacy `vo=libmpv` render API (which lacks Dolby Vision RPU and
/// Wayland HDR color management).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinuxVideoBackend {
    /// Native Wayland with `gpu-context=waylandvk`, `wp_color_management_v1`
    /// HDR10/HLG passthrough, and a dedicated `wl_subsurface` underneath GTK4's
    /// SDR controls layer.
    WaylandSubsurface,
    /// X11 fallback using `gpu-context=x11vk` + `--wid` with `libplacebo`
    /// HDR/Dolby Vision tone mapping to SDR.
    X11Wid,
    /// Unknown or headless display backend.
    Unknown,
}

pub struct PlayerSurface {
    container: gtk4::Box,
    backend: LinuxVideoBackend,
}

impl PlayerSurface {
    pub fn new() -> Self {
        let container = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        container.set_hexpand(true);
        container.set_vexpand(true);

        let backend = detect_backend();
        Self { container, backend }
    }

    pub fn widget(&self) -> &gtk4::Widget {
        self.container.upcast_ref()
    }

    pub fn backend(&self) -> LinuxVideoBackend {
        self.backend
    }

    pub fn backend_summary(&self) -> &'static str {
        match self.backend {
            LinuxVideoBackend::WaylandSubsurface => "Wayland (waylandvk HDR subsurface)",
            LinuxVideoBackend::X11Wid => "X11 (x11vk wid)",
            LinuxVideoBackend::Unknown => "Unknown",
        }
    }
}

fn detect_backend() -> LinuxVideoBackend {
    let Some(display) = gdk::Display::default() else {
        return LinuxVideoBackend::Unknown;
    };

    let type_name = display.type_().name();
    if type_name.contains("Wayland") {
        LinuxVideoBackend::WaylandSubsurface
    } else if type_name.contains("X11") {
        LinuxVideoBackend::X11Wid
    } else {
        LinuxVideoBackend::Unknown
    }
}
