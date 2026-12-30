use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use velox_metadata::{parse_folder, Confidence, Numbering, ParsedKind, ParsedMedia};
use velox_model::library::FolderKind;

#[derive(Debug, Clone)]
struct FileExpectation {
    line_no: usize,
    file_name: String,
    keys: Vec<(String, String)>,
}

#[derive(Debug)]
struct FolderCase {
    folder: String,
    kind: FolderKind,
    files: Vec<FileExpectation>,
}

fn parse_kind(value: &str) -> FolderKind {
    match value.trim().to_ascii_lowercase().as_str() {
        "auto" | "" => FolderKind::Auto,
        "movie" => FolderKind::Movie,
        "show" => FolderKind::Show,
        other => panic!("unknown @kind {other:?}"),
    }
}

fn parse_cases(path: &Path) -> Vec<(usize, FolderCase)> {
    let text = fs::read_to_string(path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    let mut folders = Vec::new();
    let mut current: Option<(usize, FolderCase)> = None;
    for (idx, raw_line) in text.lines().enumerate() {
        let line_no = idx + 1;
        let line = raw_line.trim_end_matches('\r');
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("@kind") {
            let kind = parse_kind(rest);
            let (_, folder) = current
                .as_mut()
                .unwrap_or_else(|| panic!("{}:{line_no}: @kind before @folder", path.display()));
            folder.kind = kind;
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("@folder") {
            if let Some(case) = current.take() {
                folders.push(case);
            }
            current = Some((
                line_no,
                FolderCase {
                    folder: rest.trim().to_owned(),
                    kind: FolderKind::Auto,
                    files: Vec::new(),
                },
            ));
            continue;
        }
        let case = current
            .as_mut()
            .unwrap_or_else(|| panic!("{}:{line_no}: file line before @folder", path.display()));
        let mut parts = line.split('\t');
        let file_name = parts.next().unwrap().trim().to_owned();
        let mut keys = Vec::new();
        for part in parts {
            let part = part.trim();
            if part.is_empty() {
                continue;
            }
            let (k, v) = part
                .split_once('=')
                .unwrap_or_else(|| panic!("{}:{line_no}: bad key {part:?}", path.display()));
            keys.push((k.trim().to_ascii_lowercase(), v.trim().to_owned()));
        }
        case.1.files.push(FileExpectation {
            line_no,
            file_name,
            keys,
        });
    }
    if let Some(case) = current.take() {
        folders.push(case);
    }
    folders
        .into_iter()
        .filter(|(_, case)| !case.files.is_empty())
        .collect()
}

fn kind_label(media: &ParsedMedia) -> &'static str {
    match media.kind {
        ParsedKind::Movie => "movie",
        ParsedKind::Episode => "episode",
        ParsedKind::Extra(_) => "extra",
        ParsedKind::Disc => "disc",
        ParsedKind::Unknown => "unknown",
    }
}

fn episodes_list(value: &str) -> Result<Vec<u32>, String> {
    let mut out = Vec::new();
    for part in value.split(',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        out.push(
            part.parse::<u32>()
                .map_err(|_| format!("bad episode number {part:?}"))?,
        );
    }
    Ok(out)
}

fn actual_season(media: &ParsedMedia) -> Option<u32> {
    match &media.numbering {
        Numbering::Season { season, .. } => Some(*season),
        Numbering::Date { season, .. } | Numbering::MonthDay { season, .. } => *season,
        _ => None,
    }
}

fn canonical_hdr(value: &str) -> Option<String> {
    let v = value.trim().to_ascii_lowercase();
    match v.as_str() {
        "" | "none" | "sdr" => Some("SDR".into()),
        "hdr10" => Some("HDR10".into()),
        "hdr10+" | "hdr10plus" | "hdr10 plus" => Some("HDR10+".into()),
        "hlg" => Some("HLG".into()),
        "dv" | "dovi" | "dolbyvision" | "dolby vision" | "dolby_vision" => Some("DV".into()),
        _ => None,
    }
}

fn actual_hdr_set(media: &ParsedMedia) -> BTreeSet<String> {
    if media.release.hdr.is_empty() {
        let mut set = BTreeSet::new();
        set.insert("SDR".to_owned());
        return set;
    }
    media
        .release
        .hdr
        .iter()
        .map(|h| match h {
            velox_model::HdrFormat::Sdr => "SDR".to_owned(),
            velox_model::HdrFormat::Hdr10 => "HDR10".to_owned(),
            velox_model::HdrFormat::Hdr10Plus => "HDR10+".to_owned(),
            velox_model::HdrFormat::Hlg => "HLG".to_owned(),
            velox_model::HdrFormat::DolbyVision => "DV".to_owned(),
        })
        .collect()
}

fn expected_hdr_set(value: &str) -> BTreeSet<String> {
    value.split(',').filter_map(canonical_hdr).collect()
}

fn normalize_edition(value: &str) -> String {
    value
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

fn parse_part_value(value: &str) -> Option<u32> {
    let trimmed = value.trim();
    if trimmed == "-" {
        return None;
    }
    if let Ok(n) = trimmed.parse::<u32>() {
        return Some(n);
    }
    let digits: String = trimmed
        .chars()
        .skip_while(|c| !c.is_ascii_digit())
        .take_while(|c| c.is_ascii_digit())
        .collect();
    digits.parse::<u32>().ok()
}

fn compare_file(
    file_label: &str,
    expectation: &FileExpectation,
    media: &ParsedMedia,
    errors: &mut Vec<String>,
) {
    let loc = format!(
        "{file_label}:{} [{}]",
        expectation.line_no, expectation.file_name
    );
    let mut fail = |key: &str, expected: String, actual: String| {
        errors.push(format!("{loc} {key}: expected {expected}, got {actual}"));
    };
    for (key, value) in &expectation.keys {
        match key.as_str() {
            "kind" => {
                let actual = kind_label(media).to_owned();
                if value.to_ascii_lowercase() != actual {
                    fail("kind", value.clone(), actual);
                }
            }
            "title" => {
                let actual = media
                    .titles
                    .first()
                    .map(|t| t.text.clone())
                    .unwrap_or_else(|| "<none>".to_owned());
                if actual != *value {
                    fail("title", value.clone(), actual);
                }
            }
            "alt" => {
                if !media.titles.iter().any(|t| t.text == *value) {
                    let actual = media
                        .titles
                        .iter()
                        .map(|t| t.text.as_str())
                        .collect::<Vec<_>>()
                        .join(" | ");
                    fail("alt", value.clone(), actual);
                }
            }
            "year" => {
                if value == "-" {
                    if media.year.is_some() {
                        fail("year", "-".into(), format!("{:?}", media.year));
                    }
                } else {
                    let expected = value.parse::<u16>().unwrap_or(0);
                    if media.year != Some(expected) {
                        fail("year", value.clone(), format!("{:?}", media.year));
                    }
                }
            }
            "s" => {
                let expected = value.parse::<u32>().unwrap_or(u32::MAX);
                let actual = actual_season(media);
                if actual != Some(expected) {
                    fail("s", value.clone(), format!("{actual:?}"));
                }
            }
            "e" => match episodes_list(value) {
                Ok(expected) => {
                    let actual = match &media.numbering {
                        Numbering::Season { episodes, .. } | Numbering::Running { episodes } => {
                            Some(episodes.clone())
                        }
                        _ => None,
                    };
                    if actual.as_ref() != Some(&expected) {
                        fail("e", value.clone(), format!("{actual:?}"));
                    }
                }
                Err(e) => fail("e", value.clone(), e),
            },
            "run" => match episodes_list(value) {
                Ok(expected) => {
                    let actual = match &media.numbering {
                        Numbering::Running { episodes } => Some(episodes.clone()),
                        _ => None,
                    };
                    if actual.as_ref() != Some(&expected) {
                        fail("run", value.clone(), format!("{actual:?}"));
                    }
                }
                Err(e) => fail("run", value.clone(), e),
            },
            "issue" => {
                let actual = match &media.numbering {
                    Numbering::Date { issue, .. } => issue.map(|n| n.to_string()),
                    _ => None,
                };
                let ok = if value == "-" {
                    actual.is_none()
                } else {
                    actual.as_deref() == Some(value)
                };
                if !ok {
                    fail("issue", value.clone(), format!("{actual:?}"));
                }
            }
            "final" | "finalseason" => {
                let expected = matches!(
                    value.trim().to_ascii_lowercase().as_str(),
                    "true" | "1" | "yes"
                );
                if media.final_season != expected {
                    fail(
                        "final",
                        expected.to_string(),
                        media.final_season.to_string(),
                    );
                }
            }
            "airdate" => {
                let actual = media
                    .air_date
                    .map(|d| format!("{:04}-{:02}-{:02}", d.year, d.month, d.day));
                let ok = if value == "-" {
                    actual.is_none()
                } else {
                    actual.as_deref() == Some(value)
                };
                if !ok {
                    fail("airdate", value.clone(), format!("{actual:?}"));
                }
            }
            "date" => {
                let actual = match &media.numbering {
                    Numbering::Date {
                        year, month, day, ..
                    } => format!("{year:04}-{month:02}-{day:02}"),
                    _ => "<none>".to_owned(),
                };
                let ok = if value == "-" {
                    !matches!(media.numbering, Numbering::Date { .. })
                } else {
                    actual == *value
                };
                if !ok {
                    fail("date", value.clone(), actual);
                }
            }
            "special" => {
                let actual = match &media.numbering {
                    Numbering::Special { number, label } => {
                        let n = number
                            .map(|n| n.to_string())
                            .unwrap_or_else(|| "-".to_owned());
                        format!("{n} ({label})")
                    }
                    _ => "<none>".to_owned(),
                };
                let ok = match &media.numbering {
                    Numbering::Special { number, label } => {
                        let v = value.trim().to_ascii_lowercase();
                        if matches!(v.as_str(), "1" | "true" | "yes") {
                            true
                        } else if value == "-" {
                            number.is_none()
                        } else {
                            normalize_edition(label) == normalize_edition(value)
                        }
                    }
                    _ => false,
                };
                if !ok {
                    fail("special", value.clone(), actual);
                }
            }
            "number" => {
                let actual = match &media.numbering {
                    Numbering::None => "-".to_owned(),
                    Numbering::Season { episodes, .. } | Numbering::Running { episodes } => {
                        episodes
                            .iter()
                            .map(|n| n.to_string())
                            .collect::<Vec<_>>()
                            .join(",")
                    }
                    Numbering::Date { .. } => "date".to_owned(),
                    Numbering::MonthDay { .. } => "month day".to_owned(),
                    Numbering::Special { .. } => "special".to_owned(),
                };
                if actual != *value {
                    fail("number", value.clone(), actual);
                }
            }
            "spnum" => {
                let actual = match &media.numbering {
                    Numbering::Special { number, label } => {
                        let n = number
                            .map(|n| n.to_string())
                            .unwrap_or_else(|| "-".to_owned());
                        format!("{n} ({label})")
                    }
                    _ => "<none>".to_owned(),
                };
                let ok = match &media.numbering {
                    Numbering::Special { number, .. } => {
                        if value == "-" {
                            number.is_none()
                        } else {
                            value
                                .parse::<u32>()
                                .ok()
                                .is_some_and(|n| *number == Some(n))
                        }
                    }
                    _ => false,
                };
                if !ok {
                    fail("spnum", value.clone(), actual);
                }
            }
            "part" => {
                let date_part = match &media.numbering {
                    Numbering::Date { part, .. } => *part,
                    _ => None,
                };
                let actual = media.part.or(date_part);
                let ok = if value == "-" {
                    actual.is_none()
                } else {
                    parse_part_value(value).is_some_and(|n| actual == Some(n))
                };
                if !ok {
                    fail("part", value.clone(), format!("{actual:?}"));
                }
            }
            "edition" => {
                let actual = media.edition.clone().unwrap_or_else(|| "-".to_owned());
                let ok = if value == "-" {
                    actual == "-"
                } else {
                    normalize_edition(&actual) == normalize_edition(value)
                };
                if !ok {
                    fail("edition", value.clone(), actual);
                }
            }
            "tmdb" => {
                let expected = value.parse::<u64>().unwrap_or(u64::MAX);
                if media.ids.tmdb != Some(expected) {
                    fail("tmdb", value.clone(), format!("{:?}", media.ids.tmdb));
                }
            }
            "imdb" => {
                let actual = media.ids.imdb.clone().unwrap_or_else(|| "-".to_owned());
                if actual != *value {
                    fail("imdb", value.clone(), actual);
                }
            }
            "tvdb" => {
                let expected = value.parse::<u64>().unwrap_or(u64::MAX);
                if media.ids.tvdb != Some(expected) {
                    fail("tvdb", value.clone(), format!("{:?}", media.ids.tvdb));
                }
            }
            "res" => {
                let actual = media
                    .release
                    .resolution
                    .clone()
                    .unwrap_or_else(|| "-".to_owned());
                if actual != *value {
                    fail("res", value.clone(), actual);
                }
            }
            "source" => {
                let actual = media
                    .release
                    .source
                    .clone()
                    .unwrap_or_else(|| "-".to_owned());
                if actual != *value {
                    fail("source", value.clone(), actual);
                }
            }
            "codec" | "video_codec" => {
                let actual = media
                    .release
                    .video_codec
                    .clone()
                    .unwrap_or_else(|| "-".to_owned());
                if actual != *value {
                    fail("codec", value.clone(), actual);
                }
            }
            "hdr" => {
                let expected = expected_hdr_set(value);
                let actual = actual_hdr_set(media);
                if expected != actual {
                    fail("hdr", format!("{expected:?}"), format!("{actual:?}"));
                }
            }
            "group" => {
                let actual = media
                    .release
                    .release_group
                    .clone()
                    .unwrap_or_else(|| "-".to_owned());
                if actual != *value {
                    fail("group", value.clone(), actual);
                }
            }
            "eptitle" => {
                let actual = media
                    .episode_title
                    .clone()
                    .unwrap_or_else(|| "-".to_owned());
                if actual != *value {
                    fail("eptitle", value.clone(), actual);
                }
            }
            "conf" => {
                let actual = match media.confidence {
                    Confidence::High => "high",
                    Confidence::Medium => "medium",
                    Confidence::Low => "low",
                };
                if value.to_ascii_lowercase() != actual {
                    fail("conf", value.clone(), actual.to_owned());
                }
            }
            other => fail("key", format!("known key (got {other})"), "unknown".into()),
        }
    }
}

#[test]
fn naming_cases() {
    let dir = match std::env::var_os("VELOX_NAMING_CASES") {
        Some(value) => PathBuf::from(value),
        None => Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/naming"),
    };
    let mut files: Vec<PathBuf> = fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("read dir {}: {e}", dir.display()))
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|path| path.extension().is_some_and(|ext| ext == "txt"))
        .collect();
    files.sort();
    assert!(
        !files.is_empty(),
        "no naming case files in {}",
        dir.display()
    );

    let mut errors = Vec::new();
    let mut total_files = 0usize;
    let mut total_folders = 0usize;
    let mut high_medium_critical_errors = 0usize;
    for path in files {
        let label = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("<file>")
            .to_owned();
        let cases = parse_cases(&path);
        for (_, case) in cases {
            total_folders += 1;
            let names: Vec<&str> = case.files.iter().map(|f| f.file_name.as_str()).collect();
            let parsed = parse_folder(&case.folder, &names, case.kind);
            if parsed.len() != case.files.len() {
                errors.push(format!(
                    "{label}: folder {:?} returned {} results for {} files",
                    case.folder,
                    parsed.len(),
                    case.files.len()
                ));
                continue;
            }
            for (expectation, media) in case.files.iter().zip(parsed.iter()) {
                total_files += 1;
                let error_start = errors.len();
                compare_file(&label, expectation, media, &mut errors);
                if media.confidence != Confidence::Low {
                    for message in &errors[error_start..] {
                        if [
                            "title", "s", "e", "run", "special", "spnum", "date", "issue", "part",
                        ]
                        .iter()
                        .any(|key| message.contains(&format!("] {key}:")))
                        {
                            high_medium_critical_errors += 1;
                        }
                    }
                }
            }
        }
    }
    if !errors.is_empty() {
        panic!(
            "{} naming expectation(s) failed:\n{}",
            errors.len(),
            errors.join("\n")
        );
    }
    assert_eq!(
        high_medium_critical_errors, 0,
        "high/medium confidence title/season/episode mismatch count must be zero"
    );
    eprintln!("naming cases: {total_files} files in {total_folders} folders passed");
}
