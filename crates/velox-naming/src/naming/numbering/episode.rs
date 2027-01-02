use super::*;

pub(super) fn consume_se_continuation(
    work: &str,
    mut pos: usize,
    season: Option<u32>,
    last: &mut u32,
    episodes: &mut Vec<u32>,
) -> usize {
    static RE_AMP: OnceLock<Regex> = OnceLock::new();
    static RE_SEP_E: OnceLock<Regex> = OnceLock::new();
    static RE_SEP_BARE: OnceLock<Regex> = OnceLock::new();
    static RE_NEXT_E: OnceLock<Regex> = OnceLock::new();
    let re_amp = re_cell(
        &RE_AMP,
        r"(?i)^\s*[&+]\s*(?:S(\d{1,2})[ ._-]?)?E(\d{1,4})(?:v\d+)?",
    );
    let re_sep_e = re_cell(&RE_SEP_E, r"(?i)^([._\-~+])(?:E|e)(\d{1,4})(?:v\d+)?");
    let re_sep_bare = re_cell(&RE_SEP_BARE, r"^([._\-~+])(\d{1,2})(?:v\d+)?");
    let re_next_e = re_cell(&RE_NEXT_E, r"(?i)^(?:E|e)(\d{1,4})(?:v\d+)?");
    loop {
        let rest = &work[pos..];
        if rest.is_empty() {
            break;
        }
        if let Some(cap) = re_amp.captures(rest) {
            if let Some(sm) = cap.get(1) {
                if season.is_some_and(|s| sm.as_str().parse::<u32>().ok() != Some(s)) {
                    break;
                }
            }
            let full = cap.get(0).unwrap();
            let next_after = work[pos + full.end()..].chars().next();
            if next_after.is_some_and(|c| c.is_ascii_alphanumeric() && !matches!(c, 'E' | 'e')) {
                break;
            }
            if let Some(m) = cap.get(2) {
                if let Ok(v) = m.as_str().parse::<u32>() {
                    episodes.push(v);
                    *last = v;
                    pos += full.end();
                    continue;
                }
            }
            break;
        }
        if let Some(cap) = re_sep_e.captures(rest) {
            let full = cap.get(0).unwrap();
            let next_after = work[pos + full.end()..].chars().next();
            if next_after.is_some_and(|c| c.is_ascii_alphanumeric() && !matches!(c, 'E' | 'e')) {
                break;
            }
            let sep = cap.get(1).unwrap().as_str();
            let m = cap.get(2).unwrap();
            if let Ok(v) = m.as_str().parse::<u32>() {
                if sep == "-" || sep == "~" {
                    expand_range(*last, v, episodes);
                } else {
                    episodes.push(v);
                }
                *last = v;
                pos += full.end();
                continue;
            }
            break;
        }
        if let Some(cap) = re_sep_bare.captures(rest) {
            let full = cap.get(0).unwrap();
            let after_all = &work[pos + full.end()..];
            let next_after = after_all.chars().next();
            if next_after.is_some_and(|c| c.is_ascii_alphanumeric() && !matches!(c, 'E' | 'e')) {
                break;
            }
            let sep = cap.get(1).unwrap().as_str();
            if sep == "." || sep == "_" && next_after.is_some_and(|c| c.is_whitespace()) {
                let next_word = after_all.trim_start();
                if next_word
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_alphanumeric() && !c.is_ascii_digit())
                {
                    break;
                }
            }
            let m = cap.get(2).unwrap();
            if let Ok(v) = m.as_str().parse::<u32>() {
                if sep == "-" || sep == "~" {
                    expand_range(*last, v, episodes);
                } else {
                    episodes.push(v);
                }
                *last = v;
                pos += full.end();
                continue;
            }
            break;
        }
        if let Some(cap) = re_next_e.captures(rest) {
            let full = cap.get(0).unwrap();
            let next_after = work[pos + full.end()..].chars().next();
            if next_after.is_some_and(|c| c.is_ascii_alphanumeric() && !matches!(c, 'E' | 'e')) {
                break;
            }
            if let Some(m) = cap.get(1) {
                if let Ok(v) = m.as_str().parse::<u32>() {
                    episodes.push(v);
                    *last = v;
                    pos += full.end();
                    continue;
                }
            }
            break;
        }
        break;
    }
    pos
}

pub(super) fn match_s_e(work: &str) -> Option<NumberingHit> {
    static SE_RE: OnceLock<Regex> = OnceLock::new();
    let re = re_cell(
        &SE_RE,
        r"(?i)(?:^|[^A-Za-z0-9])S(\d{1,2})[ ._-]*(?:EP|E)[ ._-]?(\d{1,4})",
    );
    {
        let cap = re.captures_iter(work).next()?;
        let season_m = cap.get(1)?;
        let ep_m = cap.get(2)?;
        let season = season_m.as_str().parse::<u32>().ok()?;
        let first = ep_m.as_str().parse::<u32>().ok()?;
        let start = season_m.start() - 1; // literal 'S'
        let mut episodes = vec![first];
        let mut end = ep_m.end();
        if work[end..].starts_with('v') || work[end..].starts_with('V') {
            let rest = &work[end + 1..];
            let digits = rest.chars().take_while(|c| c.is_ascii_digit()).count();
            if digits > 0 {
                end += 1 + digits;
            }
        }
        let mut last = first;
        end = consume_se_continuation(work, end, Some(season), &mut last, &mut episodes);
        episodes.sort_unstable();
        episodes.dedup();
        let numbering = Numbering::Season {
            season,
            episodes,
            explicit_season: true,
        };
        Some(NumberingHit {
            numbering,
            start,
            end,
            strength: HitStrength::Strong,
            extra_part: None,
        })
    }
}

pub(super) fn match_x_episode(work: &str) -> Option<NumberingHit> {
    static X_RE: OnceLock<Regex> = OnceLock::new();
    static X_RANGE_RE: OnceLock<Regex> = OnceLock::new();
    static X_AMP_RE: OnceLock<Regex> = OnceLock::new();
    let re = re_cell(
        &X_RE,
        r"(?:^|[^A-Za-z0-9])(\d{1,2})[xX](\d{1,3})(?:$|[^A-Za-z0-9])",
    );
    let range_re = re_cell(&X_RANGE_RE, r"^[-~](\d{1,2})(?:$|[^0-9A-Za-z])");
    let amp_re = re_cell(
        &X_AMP_RE,
        r"(?i)^\s*[&+]\s*(\d{1,2})[xX](\d{1,3})(?:$|[^A-Za-z0-9])",
    );
    {
        let cap = re.captures_iter(work).next()?;
        let sm = cap.get(1)?;
        let em = cap.get(2)?;
        let season = sm.as_str().parse::<u32>().ok()?;
        let episode = em.as_str().parse::<u32>().ok()?;
        let start = sm.start();
        let mut end = em.end();
        let mut episodes = vec![episode];
        let mut last = episode;
        if let Some(rcap) = range_re.captures(&work[end..]) {
            if let Some(m) = rcap.get(1) {
                if let Ok(v) = m.as_str().parse::<u32>() {
                    expand_range(last, v, &mut episodes);
                    last = v;
                    end += rcap.get(0).unwrap().end();
                }
            }
        } else if let Some(acap) = amp_re.captures(&work[end..]) {
            let s2 = acap.get(1).unwrap().as_str().parse::<u32>().ok()?;
            let e2 = acap.get(2).unwrap().as_str().parse::<u32>().ok()?;
            if s2 == season {
                episodes.push(e2);
                end += acap.get(0).unwrap().end();
            }
        }
        let _ = last;
        episodes.sort_unstable();
        episodes.dedup();
        Some(NumberingHit {
            numbering: Numbering::Season {
                season,
                episodes,
                explicit_season: true,
            },
            start,
            end,
            strength: HitStrength::Strong,
            extra_part: None,
        })
    }
}

pub(super) fn match_season_word(work: &str) -> Option<NumberingHit> {
    static RE1: OnceLock<Regex> = OnceLock::new();
    static RE2: OnceLock<Regex> = OnceLock::new();
    static RE3: OnceLock<Regex> = OnceLock::new();
    static RE4: OnceLock<Regex> = OnceLock::new();
    static RE5: OnceLock<Regex> = OnceLock::new();

    // Season 1 Episode 2 / Series 1 Episode 2
    let re1 = re_cell(
        &RE1,
        r"(?i)(?:Season|Series)[ ._-]*(\d{1,2})[ ._-]*(?:Episode|Ep)[ ._-]*(\d{1,4})",
    );
    // 2nd Season - 05 / 2nd Season Episode 5
    let re2 = re_cell(
        &RE2,
        r"(?i)(\d{1,2})(?:st|nd|rd|th)[ ._-]+Season[ ._-]*(?:Episode[ ._-]*|[-–—][ ._-]*)?(\d{1,4})",
    );
    // Season 2 - 05
    let re3 = re_cell(
        &RE3,
        r"(?i)(?:Season|Series)[ ._-]*(\d{1,2})[ ._-]*[-–—][ ._-]*(\d{1,4})",
    );
    // S2 - 05
    let re4 = re_cell(&RE4, r"(?i)(?:^|[^A-Za-z0-9])S(\d{1,2})[ ._-]+(\d{1,4})");
    // Roman-numeral season followed by a dash and episode number
    let re5 = re_cell(
        &RE5,
        r"(?i)(?:^|[^A-Za-z0-9])(II|III|IV|VI|VII|VIII|IX)[ ._-]+(\d{1,4})",
    );

    let mut best: Option<(usize, NumberingHit)> = None;
    let mut consider = |hit: NumberingHit| {
        if best.as_ref().is_none_or(|(_, h)| hit.start < h.start) {
            best = Some((hit.start, hit));
        }
    };

    for cap in re1.captures_iter(work) {
        let sm = cap.get(1).unwrap();
        let em = cap.get(2).unwrap();
        let season = sm.as_str().parse::<u32>().unwrap_or(0);
        let episode = em.as_str().parse::<u32>().unwrap_or(0);
        let start = cap.get(0).unwrap().start();
        if !prev_boundary_ok(work, start) {
            continue;
        }
        consider(NumberingHit {
            numbering: Numbering::Season {
                season,
                episodes: vec![episode],
                explicit_season: true,
            },
            start,
            end: em.end(),
            strength: HitStrength::Strong,
            extra_part: None,
        });
    }
    for cap in re2.captures_iter(work) {
        let sm = cap.get(1).unwrap();
        let em = cap.get(2).unwrap();
        let season = sm.as_str().parse::<u32>().unwrap_or(0);
        let episode = em.as_str().parse::<u32>().unwrap_or(0);
        let start = cap.get(0).unwrap().start();
        if !prev_boundary_ok(work, start) {
            continue;
        }
        consider(NumberingHit {
            numbering: Numbering::Season {
                season,
                episodes: vec![episode],
                explicit_season: true,
            },
            start,
            end: em.end(),
            strength: HitStrength::Strong,
            extra_part: None,
        });
    }
    for cap in re3.captures_iter(work) {
        let sm = cap.get(1).unwrap();
        let em = cap.get(2).unwrap();
        let season = sm.as_str().parse::<u32>().unwrap_or(0);
        let episode = em.as_str().parse::<u32>().unwrap_or(0);
        let start = cap.get(0).unwrap().start();
        if !prev_boundary_ok(work, start) || is_year_number(episode) {
            continue;
        }
        consider(NumberingHit {
            numbering: Numbering::Season {
                season,
                episodes: vec![episode],
                explicit_season: true,
            },
            start,
            end: em.end(),
            strength: HitStrength::Strong,
            extra_part: None,
        });
    }
    for cap in re4.captures_iter(work) {
        let sm = cap.get(1).unwrap();
        let em = cap.get(2).unwrap();
        let season = sm.as_str().parse::<u32>().unwrap_or(0);
        let episode = em.as_str().parse::<u32>().unwrap_or(0);
        let start = sm.start() - 1; // literal 'S'
        if is_year_number(episode) {
            continue;
        }
        consider(NumberingHit {
            numbering: Numbering::Season {
                season,
                episodes: vec![episode],
                explicit_season: true,
            },
            start,
            end: em.end(),
            strength: HitStrength::Strong,
            extra_part: None,
        });
    }
    for cap in re5.captures_iter(work) {
        let sm = cap.get(1).unwrap();
        let em = cap.get(2).unwrap();
        let season = match sm.as_str().to_ascii_uppercase().as_str() {
            "II" => 2,
            "III" => 3,
            "IV" => 4,
            "V" => 5,
            "VI" => 6,
            "VII" => 7,
            "VIII" => 8,
            "IX" => 9,
            "X" => 10,
            _ => continue,
        };
        let episode = em.as_str().parse::<u32>().unwrap_or(0);
        let start = sm.start();
        if !prev_boundary_ok(work, start) || is_year_number(episode) {
            continue;
        }
        consider(NumberingHit {
            numbering: Numbering::Season {
                season,
                episodes: vec![episode],
                explicit_season: true,
            },
            start,
            end: em.end(),
            strength: HitStrength::Strong,
            extra_part: None,
        });
    }
    best.map(|(_, h)| h)
}

pub(super) fn match_n_of_m(work: &str) -> Option<NumberingHit> {
    if !contains_ascii_ci(work, "of") {
        return None;
    }
    static RE_NM: OnceLock<Regex> = OnceLock::new();
    let re = re_cell(
        &RE_NM,
        r"(?i)(?:^|[^A-Za-z0-9])(\d{1,2})\s*of\s*(\d{1,3})(?:$|[^A-Za-z0-9])",
    );
    for cap in re.captures_iter(work) {
        let a = cap.get(1).unwrap();
        let b = cap.get(2).unwrap();
        let first = a.as_str().parse::<u32>().ok()?;
        let total = b.as_str().parse::<u32>().ok()?;
        if first == 0 || total == 0 || first > total {
            continue;
        }
        return Some(NumberingHit {
            numbering: Numbering::Running {
                episodes: vec![first],
            },
            start: a.start(),
            end: b.end(),
            strength: HitStrength::Strong,
            extra_part: None,
        });
    }
    None
}

pub(super) fn match_range_label(work: &str) -> Option<NumberingHit> {
    if !work.bytes().any(|b| matches!(b, b'-' | b'~' | 0xE2)) {
        return None;
    }
    if work.is_ascii() && !work.contains("END") && !work.contains("FIN") {
        return None;
    }
    static RE_RANGE_LABEL: OnceLock<Regex> = OnceLock::new();
    let re = re_cell(
        &RE_RANGE_LABEL,
        r"(?:^|[^0-9A-Za-z])(\d{1,4})\s*[-~–—]\s*(\d{1,4})\s*(?:大结局|合集|全集|完结|END|FIN)",
    );
    for cap in re.captures_iter(work) {
        let a = cap.get(1).unwrap();
        let b = cap.get(2).unwrap();
        let first = a.as_str().parse::<u32>().ok()?;
        let last = b.as_str().parse::<u32>().ok()?;
        if is_year_number(first) || is_technical_number(first) {
            continue;
        }
        if last < first || last - first > 500 {
            continue;
        }
        let mut episodes = vec![first];
        expand_range(first, last, &mut episodes);
        let full = cap.get(0).unwrap();
        let start = a.start();
        return Some(NumberingHit {
            numbering: Numbering::Running { episodes },
            start,
            end: full.end(),
            strength: HitStrength::Strong,
            extra_part: None,
        });
    }
    None
}

pub(super) fn direct_cjk_episode_ok(work: &str, end: usize, allow: bool) -> bool {
    if allow {
        return true;
    }
    let Some(next) = work[end..].chars().next() else {
        return true;
    };
    if !crate::naming::tokens::is_cjk_ideograph(next) {
        return true;
    }
    matches!(next, '大' | '完' | '终' | '終' | '上' | '中' | '下')
}

pub(super) fn match_chinese_numbering_default(work: &str) -> Option<NumberingHit> {
    match_chinese_numbering(work, false)
}

pub(super) fn match_chinese_numbering(work: &str, allow_direct_cjk: bool) -> Option<NumberingHit> {
    if work.is_ascii() {
        return None;
    }
    static RE_RANGE: OnceLock<Regex> = OnceLock::new();
    static RE_BOTH: OnceLock<Regex> = OnceLock::new();
    static RE_SEASON_EP: OnceLock<Regex> = OnceLock::new();
    static RE_SINGLE: OnceLock<Regex> = OnceLock::new();

    let re_range = re_cell(
        &RE_RANGE,
        r"第\s*(\d{1,4})\s*[-~至到]\s*第?\s*(\d{1,4})\s*[集话話回期]",
    );
    static RE_RANGE_LABELS: OnceLock<Regex> = OnceLock::new();
    let re_range_labels = re_cell(
        &RE_RANGE_LABELS,
        r"第\s*(\d{1,4})\s*[集话話回期]\s*[-~至到]\s*第?\s*(\d{1,4})\s*[集话話回期]",
    );
    for cap in re_range_labels.captures_iter(work) {
        let a = cap.get(1).unwrap();
        let b = cap.get(2).unwrap();
        let (Some(first), Some(last)) = (
            parse_number_token(a.as_str()),
            parse_number_token(b.as_str()),
        ) else {
            continue;
        };
        let mut episodes = vec![first];
        expand_range(first, last, &mut episodes);
        let full = cap.get(0).unwrap();
        return Some(NumberingHit {
            numbering: Numbering::Running { episodes },
            start: full.start(),
            end: full.end(),
            strength: HitStrength::Strong,
            extra_part: None,
        });
    }
    for cap in re_range.captures_iter(work) {
        let a = cap.get(1).unwrap();
        let b = cap.get(2).unwrap();
        let (Some(first), Some(last)) = (
            parse_number_token(a.as_str()),
            parse_number_token(b.as_str()),
        ) else {
            continue;
        };
        let mut episodes = vec![first];
        expand_range(first, last, &mut episodes);
        let start = cap.get(0).unwrap().start();
        return Some(NumberingHit {
            numbering: Numbering::Running { episodes },
            start,
            end: cap.get(0).unwrap().end(),
            strength: HitStrength::Strong,
            extra_part: None,
        });
    }

    let re_both = re_cell(
        &RE_BOTH,
        &format!(r"第\s*({CN_NUM})\s*季[\s._-]*第?\s*({CN_NUM})\s*[集话話回期]"),
    );
    for cap in re_both.captures_iter(work) {
        let sm = cap.get(1).unwrap();
        let em = cap.get(2).unwrap();
        let Some(season) = parse_number_token(sm.as_str()) else {
            continue;
        };
        let Some(episode) = parse_number_token(em.as_str()) else {
            continue;
        };
        return Some(NumberingHit {
            numbering: Numbering::Season {
                season,
                episodes: vec![episode],
                explicit_season: true,
            },
            start: cap.get(0).unwrap().start(),
            end: cap.get(0).unwrap().end(),
            strength: HitStrength::Strong,
            extra_part: None,
        });
    }

    let re_season_ep = re_cell(
        &RE_SEASON_EP,
        &format!(
            r"第\s*({CN_NUM})\s*季[\s._-]*(\d{{1,4}})(?:\s*[-~]\s*(\d{{1,4}}))?(?:$|[^0-9A-Za-z])"
        ),
    );
    for cap in re_season_ep.captures_iter(work) {
        let sm = cap.get(1).unwrap();
        let em = cap.get(2).unwrap();
        let Some(season) = parse_number_token(sm.as_str()) else {
            continue;
        };
        let Some(episode) = parse_number_token(em.as_str()) else {
            continue;
        };
        if is_year_number(episode) {
            continue;
        }
        let mut episodes = vec![episode];
        let mut end = em.end();
        if let Some(last_m) = cap.get(3) {
            if let Some(last) = parse_number_token(last_m.as_str()) {
                if !is_year_number(last) && last != episode {
                    if last > episode && last - episode <= 500 {
                        expand_range(episode, last, &mut episodes);
                    } else {
                        episodes.push(last);
                    }
                }
                end = last_m.end();
            }
        }
        return Some(NumberingHit {
            numbering: Numbering::Season {
                season,
                episodes,
                explicit_season: true,
            },
            start: cap.get(0).unwrap().start(),
            end,
            strength: HitStrength::Strong,
            extra_part: None,
        });
    }

    // Chinese numeral season followed by a plain episode number
    static RE_SEASON_PLAIN: OnceLock<Regex> = OnceLock::new();
    let re_season_plain = re_cell(
        &RE_SEASON_PLAIN,
        &format!(r"第\s*({CN_NUM})\s*季[\s._-]*(\d{{1,3}})(?:$|[^0-9A-Za-z])"),
    );
    for cap in re_season_plain.captures_iter(work) {
        let sm = cap.get(1).unwrap();
        let em = cap.get(2).unwrap();
        let Some(season) = parse_number_token(sm.as_str()) else {
            continue;
        };
        let Some(episode) = parse_number_token(em.as_str()) else {
            continue;
        };
        if is_year_number(episode) {
            continue;
        }
        return Some(NumberingHit {
            numbering: Numbering::Season {
                season,
                episodes: vec![episode],
                explicit_season: true,
            },
            start: cap.get(0).unwrap().start(),
            end: em.end(),
            strength: HitStrength::Strong,
            extra_part: None,
        });
    }

    static RE_LIST: OnceLock<Regex> = OnceLock::new();
    let re_list = re_cell(
        &RE_LIST,
        r"第\s*([0-9零〇一二两三四五六七八九十百壹贰貳叁參参肆伍陆陸柒捌玖拾佰兩]+(?:\s*[、,，和]\s*第?\s*[0-9零〇一二两三四五六七八九十百壹贰貳叁參参肆伍陆陸柒捌玖拾佰兩]+)+)\s*[集话話回期]",
    );
    for cap in re_list.captures_iter(work) {
        let full = cap.get(0).unwrap();
        let list = cap.get(1).unwrap().as_str();
        let mut episodes = Vec::new();
        for part in list.split(['、', ',', '，', '和']) {
            let part = part.trim().trim_start_matches('第').trim();
            if let Some(n) = parse_number_token(part) {
                episodes.push(n);
            }
        }
        if !episodes.is_empty() {
            return Some(NumberingHit {
                numbering: Numbering::Running { episodes },
                start: full.start(),
                end: full.end(),
                strength: HitStrength::Strong,
                extra_part: None,
            });
        }
    }

    let re_single = re_cell(&RE_SINGLE, &format!(r"第\s*({CN_NUM})\s*[集话話回]"));
    for cap in re_single.captures_iter(work) {
        let nm = cap.get(1).unwrap();
        let Some(number) = parse_number_token(nm.as_str()) else {
            continue;
        };
        let full_end = cap.get(0).unwrap().end();
        if !direct_cjk_episode_ok(work, full_end, allow_direct_cjk) {
            continue;
        }
        return Some(NumberingHit {
            numbering: Numbering::Running {
                episodes: vec![number],
            },
            start: cap.get(0).unwrap().start(),
            end: cap.get(0).unwrap().end(),
            strength: HitStrength::Strong,
            extra_part: None,
        });
    }
    static RE_PLAIN_JI: OnceLock<Regex> = OnceLock::new();
    let re_plain_ji = re_cell(
        &RE_PLAIN_JI,
        &format!(r"(?:^|[^0-9第])({CN_NUM})(\s*[集话話回期])"),
    );
    for cap in re_plain_ji.captures_iter(work) {
        let nm = cap.get(1).unwrap();
        let suffix = cap.get(2).unwrap();
        let Some(number) = parse_number_token(nm.as_str()) else {
            continue;
        };
        if is_year_number(number) {
            continue;
        }
        if !direct_cjk_episode_ok(work, suffix.end(), allow_direct_cjk) {
            continue;
        }
        return Some(NumberingHit {
            numbering: Numbering::Running {
                episodes: vec![number],
            },
            start: nm.start(),
            end: suffix.end(),
            strength: HitStrength::Strong,
            extra_part: None,
        });
    }
    None
}

pub(super) fn match_number_final_label(work: &str) -> Option<NumberingHit> {
    static RE_NUM_FINAL: OnceLock<Regex> = OnceLock::new();
    let re = re_cell(
        &RE_NUM_FINAL,
        r"(?:^|[^0-9])(\d{1,4})(?:[ ._-]+(?:超清版?|高清版?|蓝光版?|修复版?|数码修复|4K修复|4k修复|完整版|无水印版?|收藏版|版|国语中字|国语|中字|简中|繁中|字幕|双音轨|1080p|720p|2160p|4K|4k|HD|全集|合集))*[ ._-]*(?:大结局|最终话|最終話|完结|完)(?:$|[^A-Za-z0-9])",
    );
    for cap in re.captures_iter(work) {
        let num = cap.get(1).unwrap();
        let value = num.as_str().parse::<u32>().ok()?;
        if is_year_number(value) || is_technical_number(value) {
            continue;
        }
        let full = cap.get(0).unwrap();
        if work[full.end()..]
            .chars()
            .next()
            .is_some_and(crate::naming::tokens::is_cjk_ideograph)
        {
            continue;
        }
        return Some(NumberingHit {
            numbering: Numbering::Running {
                episodes: vec![value],
            },
            start: num.start(),
            end: full.end(),
            strength: HitStrength::Strong,
            extra_part: None,
        });
    }
    None
}
