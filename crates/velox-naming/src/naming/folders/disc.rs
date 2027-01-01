use super::*;

pub(super) struct DiscContext {
    pub(super) titles: Vec<ParsedTitle>,
    pub(super) year: Option<u16>,
    pub(super) edition: Option<String>,
    pub(super) release: ReleaseInfo,
}

pub(super) fn detect_disc(segments: &[&str]) -> Option<DiscContext> {
    let mut marker_idx = None;
    for (i, seg) in segments.iter().enumerate() {
        let lower = seg.trim().to_ascii_lowercase();
        if lower == "bdmv" || lower == "video_ts" {
            marker_idx = Some(i);
            break;
        }
    }
    if marker_idx.is_none() && segments.len() >= 2 {
        let last = segments.last().map(|s| s.to_ascii_lowercase());
        let prev = segments
            .get(segments.len() - 2)
            .map(|s| s.to_ascii_lowercase());
        if last.as_deref() == Some("stream") && prev.as_deref() == Some("bdmv") {
            marker_idx = Some(segments.len() - 2);
        }
    }
    let marker_idx = marker_idx?;
    let parents = &segments[..marker_idx];
    let mut titles = Vec::new();
    let mut year = None;
    let mut edition = None;
    let mut release = ReleaseInfo::default();
    // The work layer is the nearest meaningful, non-classification parent above
    // BDMV / VIDEO_TS. Outer category folders (BD, DVD, UHD, etc.) are never titles.
    let mut work_parent: Option<(usize, &str)> = None;
    for (i, seg) in parents.iter().enumerate().rev() {
        if is_disc_classification(seg)
            || crate::naming::folder_roles::is_disc_part_folder(seg)
            || crate::naming::titles::is_meaningless_folder(seg)
        {
            continue;
        }
        work_parent = Some((i, *seg));
        break;
    }
    if let Some((i, seg)) = work_parent {
        let info = parse_folder_segment(seg);
        if info.year.is_some() {
            year = info.year;
        }
        if edition.is_none() && info.edition.is_some() {
            edition = info.edition;
        }
        let depth = parents.len() - i;
        for t in info.titles {
            if titles
                .iter()
                .all(|f: &ParsedTitle| lowercase_key(&f.text) != lowercase_key(&t))
            {
                let script = crate::naming::tokens::classify_script(&t);
                titles.push(ParsedTitle {
                    text: t,
                    script,
                    origin: TitleOrigin::Folder(depth),
                });
            }
        }
    }
    for seg in parents {
        let r = detect_release(seg);
        if r.resolution.is_some() {
            release.resolution = r.resolution;
        }
        if !r.hdr.is_empty() {
            release.hdr = r.hdr;
        }
        if r.source.is_some() {
            release.source = r.source;
        }
        if r.video_codec.is_some() {
            release.video_codec = r.video_codec;
        }
        if !r.audio.is_empty() {
            release.audio = r.audio;
        }
        if r.release_group.is_some() {
            release.release_group = r.release_group;
        }
        if !r.subtitle_languages.is_empty() {
            release.subtitle_languages = r.subtitle_languages;
        }
    }
    Some(DiscContext {
        titles,
        year,
        edition,
        release,
    })
}

pub(super) fn normalize_folder_name(s: &str) -> String {
    let trimmed = s
        .trim()
        .trim_matches(|c: char| matches!(c, '[' | ']' | '【' | '】' | '(' | ')' | '（' | '）'));
    let mut out = String::with_capacity(trimmed.len());
    let mut last_space = false;
    for c in trimmed.chars() {
        let c = if matches!(c, '_' | '-') { ' ' } else { c };
        if c.is_whitespace() {
            if !last_space {
                out.push(' ');
            }
            last_space = true;
        } else {
            last_space = false;
            for lc in c.to_lowercase() {
                out.push(lc);
            }
        }
    }
    out.trim().to_owned()
}

pub(super) fn detect_extra_folder(segments: &[&str]) -> Option<ExtraKind> {
    for seg in segments {
        let raw = seg.trim();
        let name = normalize_folder_name(raw);
        let kind = match name.as_str() {
            "extras" | "extra" | "bonus" | "bonus features" | "花絮" | "幕后" | "特典"
            | "特典映像" | "映像特典" | "特典影像" | "花絮特典" | "预告花絮" | "sps" | "scans"
            | "scan" | "メイキング" | "making" | "making of" | "behind the scenes"
            | "behindthescenes" | "behind_the_scenes" | "behind the scene" | "deleted scenes"
            | "deleted scene" | "deleted_scenes" | "interviews" | "interview" | "scenes"
            | "scene" | "shorts" | "short" | "clips" | "clip" | "other" | "others"
            | "backdrops" | "backdrop" | "删减片段" | "删减" | "采访" | "片场" => {
                Some(ExtraKind::Other)
            }
            "featurettes" | "featurette" => Some(ExtraKind::Featurette),
            "trailers" | "trailer" | "预告" | "pv" => Some(ExtraKind::Trailer),
            "sample" | "samples" => Some(ExtraKind::Sample),
            "cm" | "menu" | "ncop" | "nced" => Some(ExtraKind::Promo),
            _ => None,
        };
        if kind.is_some() {
            return kind;
        }
        if raw.chars().count() > 2 && raw.ends_with("花絮") {
            return Some(ExtraKind::Other);
        }
        if raw.chars().count() > 2 && raw.ends_with("幕后") {
            return Some(ExtraKind::Other);
        }
        if raw.chars().count() > 2 && raw.ends_with("预告片") {
            return Some(ExtraKind::Trailer);
        }
        if raw.chars().count() > 2 && raw.ends_with("删减片段") {
            return Some(ExtraKind::Other);
        }
        if raw.chars().count() > 2 && raw.ends_with("片场") {
            return Some(ExtraKind::Other);
        }
    }
    None
}

pub(super) fn detect_filename_extra(
    work: &str,
    hit: Option<&NumberingHit>,
) -> Option<(ExtraKind, usize)> {
    static RE_WORDS: OnceLock<Regex> = OnceLock::new();
    let wt = work.trim_start();
    if wt.len() >= 7 && wt.as_bytes()[..7].eq_ignore_ascii_case(b"sample-")
        || wt.len() >= 7 && wt.as_bytes()[..7].eq_ignore_ascii_case(b"sample_")
        || wt.len() >= 7 && wt.as_bytes()[..7].eq_ignore_ascii_case(b"sample.")
        || wt.len() >= 7 && wt.as_bytes()[..7].eq_ignore_ascii_case(b"sample ")
    {
        return Some((ExtraKind::Sample, 0));
    }
    static RE_BEHIND: OnceLock<Regex> = OnceLock::new();
    let ends_alpha = work
        .trim_end()
        .chars()
        .next_back()
        .is_some_and(|c| c.is_ascii_alphabetic());
    let behind_re = re_cell(
        &RE_BEHIND,
        r"(?i)([-._ ]+)(behindthescenes|behind[ ._-]?the[ ._-]?scenes|deleted(?:[ ._-]?scenes)?|featurettes?|interview|scene|short|trailer|other)\s*$",
    );
    if ends_alpha {
        if let Some(cap) = behind_re.captures(work) {
            let sep = cap.get(1).unwrap().as_str();
            let token_m = cap.get(2).unwrap();
            let suffix_style = sep
                .chars()
                .next_back()
                .is_some_and(|c| matches!(c, '-' | '.' | '_'));
            if hit.is_none() || suffix_style {
                let m = cap.get(0).unwrap();
                let token = token_m.as_str().to_ascii_lowercase();
                let kind = if token.contains("trailer") {
                    ExtraKind::Trailer
                } else if token.contains("featurette") {
                    ExtraKind::Featurette
                } else {
                    ExtraKind::Other
                };
                return Some((kind, m.start()));
            }
        }
    }
    for marker in ["预告片", "片花", "片头曲", "片尾曲", "主题曲", "插曲"] {
        if let Some(pos) = work.find(marker) {
            let kind = if marker.starts_with("预告") || marker.starts_with("片花") {
                ExtraKind::Trailer
            } else if marker.contains("曲") && (work.contains("片头") || work.contains("片尾"))
            {
                ExtraKind::Promo
            } else {
                ExtraKind::Other
            };
            return Some((kind, pos));
        }
    }
    if let Some(pos) = work.find("预告") {
        let after = work[pos + "预告".len()..].trim_matches([' ', '.', '_', '-']);
        let after_is_noise = after.is_empty() || find_release_start(after) == Some(0);
        let marker_pos = if pos == 0 && !after_is_noise {
            work.len()
        } else {
            pos
        };
        return Some((ExtraKind::Trailer, marker_pos));
    }
    for marker in ["花絮", "幕后"] {
        if let Some(pos) = work.find(marker) {
            let after = work[pos + marker.len()..].trim_matches([' ', '.', '_', '-']);
            let after_is_noise = after.is_empty() || find_release_start(after) == Some(0);
            let marker_pos = if pos == 0 && !after_is_noise {
                work.len()
            } else {
                pos
            };
            return Some((ExtraKind::Other, marker_pos));
        }
    }
    let re = re_cell(
        &RE_WORDS,
        r"(?i)(?:^|[^A-Za-z0-9])(NCOP\d*|NCED(?:\d+|_[A-Za-z0-9]+)?|CREDITLESS|FEATURETTES?|EXTRAS?|TRAILER|SAMPLE|MENU(?:\d+|\s+VOL\.?\s*\d+)?|PV\d*|CM\d*)(?:$|[^A-Za-z0-9])",
    );
    for cap in re.captures_iter(work) {
        let m = cap.get(1)?;
        let raw = m.as_str();
        let lower = raw.to_ascii_lowercase();
        let kind_token = if lower.starts_with("ncop") {
            "ncop"
        } else if lower.starts_with("nced") {
            "nced"
        } else if lower.starts_with("creditless") {
            "creditless"
        } else if lower.starts_with("menu") {
            "menu"
        } else if lower.starts_with("pv") {
            "pv"
        } else if lower.starts_with("cm") {
            "cm"
        } else if lower.starts_with("trailer") {
            "trailer"
        } else if lower.starts_with("sample") {
            "sample"
        } else if lower.starts_with("featurette") {
            "featurette"
        } else if lower.starts_with("extra") {
            "extra"
        } else {
            ""
        };
        let pos = m.start();
        let strong = matches!(kind_token, "ncop" | "nced" | "creditless");
        if strong {
            let kind = match kind_token {
                "ncop" => ExtraKind::CleanOpening,
                "nced" => ExtraKind::CleanEnding,
                _ => ExtraKind::Creditless,
            };
            return Some((kind, pos));
        }
        // Context-sensitive markers: The Menu Board 2022 is a movie title.
        let before = &work[..pos];
        let prev_non_ws = before.trim_end().chars().next_back();
        let immediate_prev = before.chars().next_back();
        let last_open = before.rfind(['[', '【', '(']);
        let last_close = before.rfind([']', '】', ')']);
        let inside_bracket = last_open.is_some_and(|o| last_close.is_none_or(|c| o > c))
            && work[m.end()..].find([']', '】', ')']).is_some();
        let hyphen_prefixed = prev_non_ws == Some('-');
        let suffix_separated = immediate_prev.is_some_and(|c| matches!(c, '-' | '.' | '_'));
        let all_upper = raw.chars().all(|c| !c.is_ascii_lowercase());
        let after = work[m.end()..].trim_start_matches([' ', '.', '_', '-']);
        let after_is_release_or_empty = after.is_empty()
            || after.starts_with('[')
            || after.starts_with('【')
            || after.starts_with('(')
            || find_release_start(after) == Some(0);
        let is_short_upper = matches!(kind_token, "pv" | "cm") && all_upper;
        let ambiguous_title_word =
            matches!(kind_token, "trailer" | "sample" | "featurette" | "extra");
        let after_numbering = hit.is_some_and(|h| pos >= h.end);
        let context_ok = if hit.is_some() && ambiguous_title_word {
            suffix_separated && after_is_release_or_empty
        } else {
            inside_bracket
                || hyphen_prefixed
                || after_numbering
                || after_is_release_or_empty
                || is_short_upper
        };
        if context_ok {
            let kind = match kind_token {
                "trailer" => ExtraKind::Trailer,
                "sample" => ExtraKind::Sample,
                "menu" => ExtraKind::Menu,
                "pv" | "cm" => ExtraKind::Promo,
                "featurette" => ExtraKind::Featurette,
                "extra" => ExtraKind::Other,
                _ => ExtraKind::Other,
            };
            return Some((kind, pos));
        }
    }
    None
}
