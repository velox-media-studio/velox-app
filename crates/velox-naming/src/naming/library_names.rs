//! Checks for a library built from names alone, where no catalog will correct
//! a wrong title: whether a name says which film or show this is.

use std::sync::OnceLock;

use regex::Regex;
use velox_model::library::FolderKind;

use super::title_checks::{is_pure_numeric_title, is_suspicious_title};
use super::titles::is_tag_only_text;
use super::tokens::{is_camcorder_or_garbage, is_camera_timestamp_stem, re_cell};
use super::{parse_folder, TitleOrigin};

/// Whether `title` is more than technical tags or a placeholder word. Numbers
/// are judged by [`is_number_title`]: some films are named by one.
pub fn is_descriptive_title(title: &str) -> bool {
    let title = title.trim();
    // Several labels in a row, such as a resolution and a codec.
    let words = title.split_whitespace();
    if words.clone().count() > 1 && words.clone().all(is_suspicious_title) {
        return false;
    }
    title.chars().any(char::is_alphanumeric)
        && (is_pure_numeric_title(title)
            || (!is_suspicious_title(title)
                && !is_tag_only_text(title)
                && !["output", "export", "render"]
                    .iter()
                    .any(|word| title.eq_ignore_ascii_case(word))))
}

/// Whether `title` is nothing but digits.
pub fn is_number_title(title: &str) -> bool {
    is_pure_numeric_title(title)
}

/// Whether a file stem is a DVD title set, such as `VTS_01_1`.
pub fn is_dvd_stem(stem: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    re_cell(&RE, r"(?i)^(?:VTS_\d{1,2}_\d|VIDEO_TS)$").is_match(stem.trim())
}

/// Whether a file stem is one a phone, camera, recorder or chat app gives, as
/// opposed to the playlist or track numbers of a disc.
pub fn is_capture_stem(stem: &str) -> bool {
    let stem = stem.trim();
    if is_camera_timestamp_stem(stem) {
        return true;
    }
    // Disc playlists and tracks are short numbers; longer ones are export ids.
    if is_pure_numeric_title(stem) {
        return stem.len() > 5;
    }
    !is_dvd_stem(stem) && is_camcorder_or_garbage(stem)
}

/// Whether a folder path runs through a phone album or home video folder.
pub fn is_capture_folder(folder: &str) -> bool {
    // A segment counts when it is made of these words and nothing else, so a
    // film or show that merely mentions a camera is not caught.
    const CAPTURE: &[&str] = &[
        "手机",
        "相机",
        "相册",
        "照片",
        "相片",
        "录像",
        "录屏",
        "dcim",
        "albums",
        "album",
        "cameraroll",
        "camera",
        "screenshots",
        "screenshot",
        "screenrecordings",
        "recordings",
        "homevideos",
        "homevideo",
        "photos",
        "photo",
    ];
    const FILLER: &[&str] = &[
        "家庭", "我的", "视频", "备份", "导入", "导出", "backup", "import", "export", "my",
        "videos", "video", "apple",
    ];
    folder.split('/').any(|segment| {
        let letters: String = segment
            .chars()
            .filter(|c| c.is_alphabetic())
            .flat_map(char::to_lowercase)
            .collect();
        let mut rest = letters.as_str();
        let mut capture = false;
        while !rest.is_empty() {
            if let Some(term) = CAPTURE.iter().find(|term| rest.starts_with(**term)) {
                capture = true;
                rest = &rest[term.len()..];
            } else if let Some(term) = FILLER.iter().find(|term| rest.starts_with(**term)) {
                rest = &rest[term.len()..];
            } else {
                return false;
            }
        }
        capture
    })
}

/// The title and year the folder itself gives a film kept in it, when its name
/// is a title and not a category such as `Movies`.
pub fn folder_film_title(folder: &str) -> Option<(String, Option<u16>)> {
    if folder.is_empty() {
        return None;
    }
    let parsed = parse_folder(folder, &["movie.mkv"], FolderKind::Auto).pop()?;
    let title = parsed
        .titles
        .iter()
        .find(|title| title.origin == TitleOrigin::Folder(1))?;
    is_descriptive_title(&title.text).then(|| (title.text.clone(), parsed.year))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_made_of_tags_or_placeholders_say_nothing() {
        for title in ["1080P X265", "1080p", "movie", "Output", "..."] {
            assert!(!is_descriptive_title(title), "{title}");
        }
        for title in ["Amber Lighthouse", "雾灯小馆", "2046"] {
            assert!(is_descriptive_title(title), "{title}");
        }
    }

    #[test]
    fn camera_names_are_told_from_disc_numbers() {
        for stem in [
            "IMG_1234",
            "VID_20240101_120000",
            "MVI_0042",
            "20240101_120000",
            "mmexport1672531200000",
            "1672531200000",
        ] {
            assert!(is_capture_stem(stem), "{stem}");
        }
        for stem in ["00012", "00800", "VTS_01_1", "movie", "1080p"] {
            assert!(!is_capture_stem(stem), "{stem}");
        }
    }

    #[test]
    fn only_folders_made_of_capture_words_are_albums() {
        for folder in [
            "DCIM/100APPLE",
            "手机相册",
            "家庭录像/2019",
            "Backup/Camera Roll",
            "Home Videos",
        ] {
            assert!(is_capture_folder(folder), "{folder}");
        }
        for folder in [
            "Movies",
            "Downloads",
            "备份/电影",
            "TV/Hidden Camera Club",
            "Films/The Album Keeper (2019)",
            "下载",
        ] {
            assert!(!is_capture_folder(folder), "{folder}");
        }
    }

    #[test]
    fn a_category_folder_names_no_film() {
        assert_eq!(
            folder_film_title("Films/Hollow Lantern (2011)"),
            Some(("Hollow Lantern".into(), Some(2011)))
        );
        for folder in ["", "Movies", "Downloads", "电影"] {
            assert_eq!(folder_film_title(folder), None, "{folder}");
        }
    }
}
