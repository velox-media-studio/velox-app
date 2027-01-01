use super::*;

pub(super) fn match_special(work: &str) -> Option<NumberingHit> {
    static RE_EN: OnceLock<Regex> = OnceLock::new();
    static RE_CN: OnceLock<Regex> = OnceLock::new();

    static RE_BRACKET_SPECIAL: OnceLock<Regex> = OnceLock::new();
    let re_bracket_special = re_cell(
        &RE_BRACKET_SPECIAL,
        r"(?i)(\d{1,4})\s*[(（]\s*(OVA|OAD|SP)\s*[)）]",
    );
    if let Some(cap) = re_bracket_special.captures(work) {
        let num = cap.get(1).unwrap();
        let label = cap.get(2).unwrap().as_str().to_ascii_uppercase();
        let number = num.as_str().parse::<u32>().ok();
        let full = cap.get(0).unwrap();
        return Some(NumberingHit {
            numbering: Numbering::Special { number, label },
            start: full.start(),
            end: full.end(),
            strength: HitStrength::Strong,
            extra_part: None,
        });
    }

    let re_cn = re_cell(
        &RE_CN,
        r"(番外篇?|特別篇|特别篇|总集篇|先导片|总决赛|最終話|最终话|大结局|(?i:新春SP|年末SP))[ ._-]*(\d{1,4})?(?:$|[^0-9A-Za-z])",
    );
    if let Some(cap) = re_cn.captures(work) {
        let marker = cap.get(0).unwrap();
        let label_m = cap.get(1).unwrap();
        let number = cap.get(2).and_then(|m| m.as_str().parse::<u32>().ok());
        let end = cap.get(2).map(|m| m.end()).unwrap_or(marker.end());
        return Some(NumberingHit {
            numbering: Numbering::Special {
                number,
                label: label_m.as_str().to_owned(),
            },
            start: marker.start(),
            end,
            strength: HitStrength::Strong,
            extra_part: None,
        });
    }

    let re_en = re_cell(
        &RE_EN,
        r"(?i)(?:^|[^A-Za-z0-9])(OVA|OAD|SP)[ ._-]*(\d{1,4})?(?:$|[^A-Za-z0-9])",
    );
    for cap in re_en.captures_iter(work) {
        let marker = cap.get(1).unwrap();
        let label = marker.as_str().to_ascii_uppercase();
        let number = cap.get(2).and_then(|m| m.as_str().parse::<u32>().ok());
        let start = marker.start();
        let end = cap.get(2).map(|m| m.end()).unwrap_or_else(|| marker.end());
        if !prev_boundary_ok(work, start) {
            continue;
        }
        return Some(NumberingHit {
            numbering: Numbering::Special { number, label },
            start,
            end,
            strength: HitStrength::Strong,
            extra_part: None,
        });
    }

    None
}

pub(super) fn match_half_episode(work: &str) -> Option<NumberingHit> {
    static RE_PREFIX: OnceLock<Regex> = OnceLock::new();
    static RE_LABEL: OnceLock<Regex> = OnceLock::new();
    let prefix_re = re_cell(
        &RE_PREFIX,
        r"(?i)(?:S\d{1,2}[ ._-]*(?:[-–—][ ._-]*)?|EP|E|第|#|[\[【(（])$",
    );
    for (dot_idx, _) in work.match_indices('.') {
        if dot_idx == 0 || dot_idx + 1 >= work.len() {
            continue;
        }
        let bytes = work.as_bytes();
        let mut whole_start = dot_idx;
        while whole_start > 0 && bytes[whole_start - 1].is_ascii_digit() {
            whole_start -= 1;
        }
        let whole_len = dot_idx - whole_start;
        if whole_len == 0 || whole_len > 3 {
            continue;
        }
        if !bytes[dot_idx + 1].is_ascii_digit() {
            continue;
        }
        let frac_end = dot_idx + 2;
        let whole_s = &work[whole_start..dot_idx];
        let frac_s = &work[dot_idx + 1..frac_end];
        let Ok(whole_v) = whole_s.parse::<u32>() else {
            continue;
        };
        let Ok(frac_v) = frac_s.parse::<u32>() else {
            continue;
        };
        if matches!(
            (whole_v, frac_v),
            (5, 1) | (7, 1) | (2, 0) | (1, 0) | (6, 1)
        ) {
            continue;
        }
        let before = &work[..whole_start];
        if let Some(prev) = before.chars().next_back() {
            if prev.is_ascii_alphanumeric() {
                let lower = before.to_ascii_lowercase();
                let is_ep_marker = lower.ends_with("ep")
                    || (lower.ends_with('e')
                        && !before[..before.len() - 1]
                            .chars()
                            .next_back()
                            .is_some_and(|c| c.is_ascii_alphanumeric()));
                if !is_ep_marker {
                    continue;
                }
            } else if matches!(prev, '-' | '–' | '—') {
                let before_dash = &before[..before.len() - prev.len_utf8()];
                if before_dash
                    .chars()
                    .next_back()
                    .is_some_and(|c| c.is_ascii_alphanumeric())
                {
                    continue;
                }
            }
        }
        let after = &work[frac_end..];
        if let Some(next) = after.chars().next() {
            let allowed = next.is_whitespace()
                || matches!(
                    next,
                    '话' | '話'
                        | '集'
                        | '回'
                        | '['
                        | ']'
                        | '('
                        | ')'
                        | '【'
                        | '】'
                        | '（'
                        | '）'
                        | '.'
                        | '_'
                        | '-'
                        | '–'
                        | '—'
                        | ':'
                        | '：'
                        | '/'
                );
            if !allowed {
                continue;
            }
        }
        let mut end = frac_end;
        if let Some(ch) = work[end..].chars().next() {
            if matches!(ch, '话' | '話' | '集' | '回' | ']' | ')' | '】' | '）') {
                end += ch.len_utf8();
            }
        }
        let mut start = whole_start;
        if let Some(m) = prefix_re.find_iter(before).last() {
            if m.end() == before.len() {
                start = m.start();
            }
        }
        let label_re = re_cell(
            &RE_LABEL,
            r"(?i)(?:^|[^A-Za-z0-9])(OVA|OAD|SP)(?:$|[^A-Za-z0-9])",
        );
        let label = label_re
            .captures(work)
            .and_then(|cap| cap.get(1))
            .map(|m| m.as_str().to_ascii_uppercase())
            .unwrap_or_else(|| format!("{whole_s}.{frac_s}"));
        return Some(NumberingHit {
            numbering: Numbering::Special {
                number: None,
                label,
            },
            start,
            end,
            strength: HitStrength::Strong,
            extra_part: None,
        });
    }
    None
}

pub(super) fn match_ep_prefix(work: &str) -> Option<NumberingHit> {
    static RE_EP: OnceLock<Regex> = OnceLock::new();
    static RE_HASH: OnceLock<Regex> = OnceLock::new();
    static RE_ECHAIN_START: OnceLock<Regex> = OnceLock::new();
    static RE_ECHAIN_NEXT_E: OnceLock<Regex> = OnceLock::new();
    static RE_ECHAIN_SEP_E: OnceLock<Regex> = OnceLock::new();
    static RE_ECHAIN_SEP_BARE: OnceLock<Regex> = OnceLock::new();
    static RE_ECHAIN_AMP: OnceLock<Regex> = OnceLock::new();

    let re_start = re_cell(
        &RE_ECHAIN_START,
        r"(?i)(?:^|[^A-Za-z0-9])((?:EP|E))(\d{1,4})(?:v\d+)?",
    );
    let re_next = re_cell(&RE_ECHAIN_NEXT_E, r"(?i)^E(\d{1,4})(?:v\d+)?");
    let re_sep_e = re_cell(
        &RE_ECHAIN_SEP_E,
        r"(?i)^([._\-~+])(?:EP|E)(\d{1,4})(?:v\d+)?",
    );
    let re_sep_bare = re_cell(&RE_ECHAIN_SEP_BARE, r"^([._\-~+])(\d{1,2})(?:v\d+)?");
    let re_amp = re_cell(&RE_ECHAIN_AMP, r"(?i)^\s*[&+]\s*(?:E)?(\d{1,4})(?:v\d+)?");
    for cap in re_start.captures_iter(work) {
        let marker = cap.get(1).unwrap();
        let first_m = cap.get(2).unwrap();
        let Ok(first) = first_m.as_str().parse::<u32>() else {
            continue;
        };
        let mut episodes = vec![first];
        let mut last = first;
        let mut pos = first_m.end();
        let mut end = first_m.end();
        loop {
            let rest = &work[pos..];
            if rest.is_empty() {
                break;
            }
            let mut advanced = false;
            if let Some(c) = re_next.captures(rest) {
                let full = c.get(0).unwrap();
                if !work[pos + full.end()..]
                    .chars()
                    .next()
                    .is_some_and(|ch| ch.is_ascii_alphanumeric() && !matches!(ch, 'E' | 'e'))
                {
                    if let Ok(v) = c.get(1).unwrap().as_str().parse::<u32>() {
                        episodes.push(v);
                        last = v;
                        pos += full.end();
                        end = pos;
                        advanced = true;
                    }
                }
            }
            if advanced {
                continue;
            }
            if let Some(c) = re_sep_e.captures(rest) {
                let full = c.get(0).unwrap();
                if !work[pos + full.end()..]
                    .chars()
                    .next()
                    .is_some_and(|ch| ch.is_ascii_alphanumeric() && !matches!(ch, 'E' | 'e'))
                {
                    let sep = c.get(1).unwrap().as_str();
                    if let Ok(v) = c.get(2).unwrap().as_str().parse::<u32>() {
                        if sep == "-" || sep == "~" {
                            expand_range(last, v, &mut episodes);
                        } else {
                            episodes.push(v);
                        }
                        last = v;
                        pos += full.end();
                        end = pos;
                        advanced = true;
                    }
                }
            }
            if advanced {
                continue;
            }
            if let Some(c) = re_sep_bare.captures(rest) {
                let full = c.get(0).unwrap();
                if !work[pos + full.end()..]
                    .chars()
                    .next()
                    .is_some_and(|ch| ch.is_ascii_alphanumeric() && !matches!(ch, 'E' | 'e'))
                {
                    let sep = c.get(1).unwrap().as_str();
                    if let Ok(v) = c.get(2).unwrap().as_str().parse::<u32>() {
                        if sep == "-" || sep == "~" {
                            expand_range(last, v, &mut episodes);
                        } else {
                            episodes.push(v);
                        }
                        last = v;
                        pos += full.end();
                        end = pos;
                        advanced = true;
                    }
                }
            }
            if advanced {
                continue;
            }
            if let Some(c) = re_amp.captures(rest) {
                let full = c.get(0).unwrap();
                if !work[pos + full.end()..]
                    .chars()
                    .next()
                    .is_some_and(|ch| ch.is_ascii_alphanumeric() && !matches!(ch, 'E' | 'e'))
                {
                    if let Ok(v) = c.get(1).unwrap().as_str().parse::<u32>() {
                        episodes.push(v);
                        last = v;
                        pos += full.end();
                        end = pos;
                        advanced = true;
                    }
                }
            }
            if !advanced {
                break;
            }
        }
        if episodes.len() <= 1 {
            continue;
        }
        episodes.sort_unstable();
        episodes.dedup();
        let _ = last;
        return Some(NumberingHit {
            numbering: Numbering::Running { episodes },
            start: marker.start(),
            end,
            strength: HitStrength::Strong,
            extra_part: None,
        });
    }

    let re_ep = re_cell(
        &RE_EP,
        r"(?i)(?:^|[^A-Za-z0-9])((?:EPISODE|EP|E|HD)[ ._.-]?)(\d{1,4})(?:v\d+)?(?:$|[^A-Za-z0-9])",
    );
    for cap in re_ep.captures_iter(work) {
        let marker = cap.get(1).unwrap();
        let nm = cap.get(2).unwrap();
        let ep = nm.as_str().parse::<u32>().ok()?;
        if is_year_number(ep) {
            continue;
        }
        let mut end = nm.end();
        if work[end..].starts_with('v') || work[end..].starts_with('V') {
            let digits = work[end + 1..]
                .chars()
                .take_while(|c| c.is_ascii_digit())
                .count();
            if digits > 0 {
                end += 1 + digits;
            }
        }
        return Some(NumberingHit {
            numbering: Numbering::Running { episodes: vec![ep] },
            start: marker.start(),
            end,
            strength: HitStrength::Strong,
            extra_part: None,
        });
    }

    let re_hash = re_cell(&RE_HASH, r"(?:^|[^A-Za-z0-9])#\s*(\d{1,4})(?:v\d+)?");
    for cap in re_hash.captures_iter(work) {
        let nm = cap.get(1).unwrap();
        let ep = nm.as_str().parse::<u32>().ok()?;
        if is_year_number(ep) {
            continue;
        }
        let hash_pos = full_hash_start(&cap);
        return Some(NumberingHit {
            numbering: Numbering::Running { episodes: vec![ep] },
            start: hash_pos,
            end: nm.end(),
            strength: HitStrength::Strong,
            extra_part: None,
        });
    }
    None
}

pub(super) fn full_hash_start(cap: &regex::Captures<'_>) -> usize {
    let full = cap.get(0).unwrap();
    full.as_str()
        .find('#')
        .map(|offset| full.start() + offset)
        .unwrap_or_else(|| full.start())
}

pub(super) fn match_dash_episode(work: &str) -> Option<NumberingHit> {
    static RE_DASH: OnceLock<Regex> = OnceLock::new();
    let re = re_cell(
        &RE_DASH,
        r"(?:^|[\s._])([-–—])[\s._-]*(\d{1,4})(?:v\d+)?(?:\s*[-~]\s*(\d{1,4})(?:v\d+)?)?(?:$|[\s\[\(._-])",
    );
    for cap in re.captures_iter(work) {
        let dash = cap.get(1).unwrap();
        let nm = cap.get(2).unwrap();
        let ep = nm.as_str().parse::<u32>().ok()?;
        if is_year_number(ep) || is_technical_number(ep) {
            continue;
        }
        // Decimal special `- 12.5` is handled by the special matcher.
        if work[nm.end()..].starts_with('.')
            && work[nm.end() + 1..]
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_digit())
        {
            continue;
        }
        let mut episodes = vec![ep];
        let mut end = nm.end();
        if let Some(range_m) = cap.get(3) {
            if let Ok(last) = range_m.as_str().parse::<u32>() {
                if !is_year_number(last) && !is_technical_number(last) {
                    if last > ep && last - ep <= 500 {
                        for n in (ep + 1)..=last {
                            episodes.push(n);
                        }
                    } else if last != ep {
                        episodes.push(last);
                    }
                    end = range_m.end();
                }
            }
        } else {
            let suffix = &work[end..];
            if suffix.starts_with('v') || suffix.starts_with('V') {
                let digits = suffix[1..]
                    .chars()
                    .take_while(|c| c.is_ascii_digit())
                    .count();
                if digits > 0 {
                    end += 1 + digits;
                }
            }
        }
        return Some(NumberingHit {
            numbering: Numbering::Running { episodes },
            start: dash.start(),
            end,
            strength: HitStrength::Strong,
            extra_part: None,
        });
    }
    None
}

pub(super) fn match_korean_episode(work: &str) -> Option<NumberingHit> {
    static RE_KO: OnceLock<Regex> = OnceLock::new();
    let re = re_cell(
        &RE_KO,
        r"(?:^|[^0-9A-Za-z\u{AC00}-\u{D7AF}])(?:제\s*)?(\d{1,4})\s*(?:화|회)(?:$|[^0-9A-Za-z\u{AC00}-\u{D7AF}])",
    );
    for cap in re.captures_iter(work) {
        let nm = cap.get(1).unwrap();
        let Ok(value) = nm.as_str().parse::<u32>() else {
            continue;
        };
        if is_year_number(value) || is_technical_number(value) {
            continue;
        }
        let full = cap.get(0).unwrap();
        let start = work[full.start()..full.end()]
            .find(|c: char| c == '제' || c.is_ascii_digit())
            .map(|off| full.start() + off)
            .unwrap_or(full.start());
        let end = nm.end()
            + work[nm.end()..]
                .chars()
                .next()
                .map(|c| c.len_utf8())
                .unwrap_or(0);
        return Some(NumberingHit {
            numbering: Numbering::Running {
                episodes: vec![value],
            },
            start,
            end,
            strength: HitStrength::Strong,
            extra_part: None,
        });
    }
    None
}

pub(super) fn match_bare_range(work: &str) -> Option<NumberingHit> {
    static RE_RANGE: OnceLock<Regex> = OnceLock::new();
    let re = re_cell(
        &RE_RANGE,
        r"(?:^|[^0-9A-Za-z])(\d{1,4})\s*[-~–—]\s*(\d{1,4})(?:$|[^0-9A-Za-z])",
    );
    for cap in re.captures_iter(work) {
        let a = cap.get(1).unwrap();
        let b = cap.get(2).unwrap();
        let before = &work[..a.start()];
        let opens = before.matches(['[', '【', '(', '（']).count();
        let closes = before.matches([']', '】', ')', '）']).count();
        if opens > closes {
            continue;
        }
        let (Ok(first), Ok(last)) = (a.as_str().parse::<u32>(), b.as_str().parse::<u32>()) else {
            continue;
        };
        if is_year_number(first) || is_year_number(last) {
            continue;
        }
        if is_technical_number(first) || is_technical_number(last) {
            continue;
        }
        if last < first || last - first > 3 {
            continue;
        }
        let mut episodes = vec![first];
        for n in (first + 1)..=last {
            episodes.push(n);
        }
        return Some(NumberingHit {
            numbering: Numbering::Running { episodes },
            start: a.start(),
            end: b.end(),
            strength: HitStrength::Strong,
            extra_part: None,
        });
    }
    None
}

pub(super) fn match_bracket_episode(work: &str) -> Option<NumberingHit> {
    static RE_BRACKET: OnceLock<Regex> = OnceLock::new();
    let re = re_cell(
        &RE_BRACKET,
        r"(?i)[\[【]\s*(\d{1,4})(?:v\d+)?(?:\s*[-~]\s*(\d{1,4})(?:v\d+)?)?\s*(?:(?:END|FIN|FINAL|COMPLETE|完|全|合集|全集))?\s*[\]】]",
    );
    for cap in re.captures_iter(work) {
        let a = cap.get(1).unwrap();
        let first = a.as_str().parse::<u32>().ok()?;
        if is_year_number(first) || is_technical_number(first) {
            continue;
        }
        let mut episodes = vec![first];
        if let Some(b) = cap.get(2) {
            if let Ok(last) = b.as_str().parse::<u32>() {
                if last != first && !is_year_number(last) && !is_technical_number(last) {
                    expand_range(first, last, &mut episodes);
                }
            }
        }
        let full = cap.get(0).unwrap();
        return Some(NumberingHit {
            numbering: Numbering::Running { episodes },
            start: full.start(),
            end: full.end(),
            strength: HitStrength::Weak,
            extra_part: None,
        });
    }
    None
}

pub(super) fn match_bare_leading(work: &str) -> Option<NumberingHit> {
    let trimmed_start = work.len() - work.trim_start().len();
    let rest = &work[trimmed_start..];
    let bytes = rest.as_bytes();
    let mut digit_len = 0;
    while digit_len < bytes.len() && bytes[digit_len].is_ascii_digit() && digit_len < 5 {
        digit_len += 1;
    }
    if digit_len == 0 || digit_len > 4 {
        return None;
    }
    let digits = &rest[..digit_len];
    let value = digits.parse::<u32>().ok()?;
    if matches!(value, 9 | 24 | 30 | 86) {
        return None;
    }
    let starts_zero = digits.starts_with('0');
    if digit_len == 3 && !starts_zero {
        return None;
    }
    if digit_len == 4 {
        return None;
    }
    let mut after = digit_len;
    if rest[after..].starts_with('v') || rest[after..].starts_with('V') {
        let suffix = &rest[after + 1..];
        let vlen = suffix.chars().take_while(|c| c.is_ascii_digit()).count();
        if vlen > 0 {
            after += 1 + vlen;
        }
    }
    let tail = &rest[after..];
    if !starts_zero
        && contains_year_token(tail)
        && tail_has_non_year_text(tail)
        && !tail.starts_with(char::is_whitespace)
    {
        return None;
    }
    if tail.is_empty() {
        if matches!(value, 24 | 9 | 86) {
            return None;
        }
    } else {
        let first = tail.chars().next()?;
        if !(first.is_whitespace() || matches!(first, '.' | '_' | '[' | '(' | '【' | '（')) {
            return None;
        }
        let tail_trimmed = tail.trim_start_matches(|c: char| {
            c.is_whitespace() || matches!(c, '.' | '_' | '-' | '[' | '(' | '【' | '（')
        });
        static RE_TAIL_MARKER: OnceLock<Regex> = OnceLock::new();
        let tail_marker = re_cell(
            &RE_TAIL_MARKER,
            r"(?i)^(?:s\d{1,2}(?:[ ._-]?e\d{1,4})?|ep?[ ._-]?\d{1,4}|season[ ._-]?\d{1,2}|series[ ._-]?\d{1,2})",
        );
        if tail_marker.is_match(tail_trimmed) {
            return None;
        }
        if first == '.' && tail[1..].chars().next().is_some_and(|c| c.is_ascii_digit()) {
            let after_digits = tail[1..].chars().find(|c| !c.is_ascii_digit());
            if !matches!(after_digits, Some('K') | Some('k')) && !starts_zero {
                return None;
            }
        }
        if tail.starts_with("((") {
            return None;
        }
    }
    Some(NumberingHit {
        numbering: Numbering::Running {
            episodes: vec![value],
        },
        start: trimmed_start,
        end: trimmed_start + after,
        strength: HitStrength::Weak,
        extra_part: None,
    })
}
