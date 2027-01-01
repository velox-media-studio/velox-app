//! The name a file goes by, wherever it is shown or matched by name.

use crate::VeloxCore;

/// The last segment of the path, except on a media server, whose paths are
/// made of ids.
pub fn file_name(core: &VeloxCore, source_id: u64, path: &str) -> String {
    core.manager
        .known_name(source_id, path)
        .or_else(|| core.db.server_file_name(source_id, path).ok().flatten())
        .unwrap_or_else(|| path.rsplit('/').next().unwrap_or(path).to_string())
}
