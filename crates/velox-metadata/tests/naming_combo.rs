use velox_metadata::parse_folder;
use velox_model::library::FolderKind;

#[path = "naming_support/mod.rs"]
mod naming_support;
use naming_support::{generate_combo_cases, numbering_ok};

#[test]
fn combo_20000_folders_title_and_episode_accuracy() {
    let cases = generate_combo_cases(20_000);
    let mut total = 0usize;
    let mut title_failures = 0usize;
    let mut title_norm_failures = 0usize;
    let mut episode_failures = 0usize;
    let mut samples: Vec<String> = Vec::new();
    for (i, c) in cases.iter().enumerate() {
        let mut names: Vec<&str> = vec![c.file.as_str()];
        names.extend(c.extra_files.iter().map(|x| x.file.as_str()));
        let parsed = parse_folder(&c.folder, &names, FolderKind::Auto);
        assert_eq!(parsed.len(), names.len());
        let primary = (
            c.title.as_str(),
            &c.expected,
            c.is_movie,
            c.expected_res.as_deref(),
            c.expected_episode_title.as_deref(),
        );
        let extras = c
            .extra_files
            .iter()
            .map(|x| (x.title.as_str(), &x.expected, x.is_movie, None, None));
        for (idx, (expected_title, expected, is_movie, exp_res, exp_eptitle)) in
            std::iter::once(primary).chain(extras).enumerate()
        {
            total += 1;
            let media = &parsed[idx];
            let actual_title = media.titles.first().map(|t| t.text.as_str()).unwrap_or("");
            if actual_title != expected_title {
                title_failures += 1;
                if samples.len() < 25 {
                    samples.push(format!(
                        "#{i} layout={} title expected {:?} got {actual_title:?} file {:?}",
                        c.folder, expected_title, names[idx]
                    ));
                }
            }
            let norm = |x: &str| -> String {
                x.chars()
                    .filter(|c| c.is_alphanumeric())
                    .flat_map(|c| c.to_lowercase())
                    .collect()
            };
            if norm(actual_title) != norm(expected_title) {
                title_norm_failures += 1;
            }
            let numbering_ok_flag =
                numbering_ok(&media.numbering, expected, media.part, media.final_season);
            let kind_ok = match c.expected_kind {
                Some("disc") => media.kind == velox_metadata::ParsedKind::Disc,
                Some("extra") => matches!(media.kind, velox_metadata::ParsedKind::Extra(_)),
                Some("movie") => {
                    media.kind == velox_metadata::ParsedKind::Movie
                        && media.numbering == velox_metadata::Numbering::None
                }
                _ if is_movie => {
                    media.kind == velox_metadata::ParsedKind::Movie
                        && media.numbering == velox_metadata::Numbering::None
                }
                _ => media.kind == velox_metadata::ParsedKind::Episode && numbering_ok_flag,
            };
            let year_ok = c.expected_year.is_none_or(|y| media.year == Some(y));
            let res_ok = exp_res.is_none_or(|r| media.release.resolution.as_deref() == Some(r));
            let ep_ok = exp_eptitle.is_none_or(|t| media.episode_title.as_deref() == Some(t));
            if !(kind_ok && year_ok && res_ok && ep_ok) {
                episode_failures += 1;
                if samples.len() < 25 {
                    samples.push(format!(
                        "#{i} layout={} file={:?} kind={:?} title={:?} num={:?} res={:?} eptitle={:?} expected={:?} res={:?} eptitle={:?}",
                        c.folder,
                        names[idx],
                        media.kind,
                        actual_title,
                        media.numbering,
                        media.release.resolution,
                        media.episode_title,
                        expected,
                        exp_res,
                        exp_eptitle
                    ));
                }
            }
        }
    }
    let title_ok = total - title_failures;
    let title_norm_ok = total - title_norm_failures;
    let episode_ok = total - episode_failures;
    eprintln!(
        "naming_combo: title_exact {title_ok}/{total} ({:.2}%), title_norm {title_norm_ok}/{total} ({:.2}%), episode {episode_ok}/{total} ({:.2}%)",
        title_ok as f64 * 100.0 / total as f64,
        title_norm_ok as f64 * 100.0 / total as f64,
        episode_ok as f64 * 100.0 / total as f64
    );
    if !samples.is_empty() {
        eprintln!("samples:\n{}", samples.join("\n"));
    }
    assert!(
        title_ok as f64 / total as f64 >= 0.999,
        "title exact accuracy below 99.9%: {title_ok}/{total}"
    );
    assert!(
        title_norm_ok as f64 / total as f64 >= 0.999,
        "title normalized accuracy below 99.9%: {title_norm_ok}/{total}"
    );
    assert!(
        episode_ok as f64 / total as f64 >= 0.999,
        "episode accuracy below 99.9%: {episode_ok}/{total}"
    );
}
