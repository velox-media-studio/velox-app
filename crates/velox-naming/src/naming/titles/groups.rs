use super::*;

fn bracket_is_episode_like(content: &str) -> bool {
    let s = content.trim();
    if s.is_empty() || s.len() > 16 {
        return false;
    }
    let lower = s.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "ova" | "oad" | "sp" | "ncop" | "nced" | "pv" | "cm"
    ) || lower.starts_with("sp") && lower[2..].chars().all(|c| c.is_ascii_digit())
        || lower.starts_with("ova") && lower[3..].chars().all(|c| c.is_ascii_digit())
        || lower.starts_with("oad") && lower[3..].chars().all(|c| c.is_ascii_digit())
    {
        return true;
    }
    static RE_CN_EP: OnceLock<Regex> = OnceLock::new();
    let cn_ep = re_cell(
        &RE_CN_EP,
        r"(?i)^第\s*[0-9零〇一二两三四五六七八九十百壹贰貳叁參参肆伍陆陸柒捌玖拾佰兩]+\s*(?:[集话話回期]|季\s*第?\s*[0-9零〇一二两三四五六七八九十百壹贰貳叁參参肆伍陆陸柒捌玖拾佰兩]+\s*[集话話回期])(?:\s*(?:END|FIN|完|完结))?$",
    );
    if cn_ep.is_match(s) {
        return true;
    }
    static RE_KO_EP: OnceLock<Regex> = OnceLock::new();
    let ko_ep = re_cell(
        &RE_KO_EP,
        r"^(?:제\s*)?\d{1,4}\s*(?:화|회)(?:\s*(?:END|FIN|完))?$",
    );
    if ko_ep.is_match(s) {
        return true;
    }
    static RE_SE_BRACKET: OnceLock<Regex> = OnceLock::new();
    let se_ep = re_cell(
        &RE_SE_BRACKET,
        r"(?i)^S\d{1,2}[ ._-]?E\d{1,4}(?:[ ._-]?E?\d{1,4})*(?:\s*(?:END|FIN|完))?$",
    );
    if se_ep.is_match(s) {
        return true;
    }
    static RE_PREFIXED_EP: OnceLock<Regex> = OnceLock::new();
    let prefixed_ep = re_cell(
        &RE_PREFIXED_EP,
        r"(?i)^(?:EP|E)\s*\d{1,4}(?:\s*[-~]\s*(?:EP|E)?\s*\d{1,4})?$",
    );
    if prefixed_ep.is_match(s) {
        return true;
    }
    if let Some(rest) = s.strip_prefix('#') {
        let digits = rest.trim();
        if !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()) {
            return true;
        }
    }
    if s.contains("合集") || s.contains("全集") || s.contains("总集") {
        return true;
    }
    let mut chars = s.chars().peekable();
    let mut digits = 0;
    while let Some(c) = chars.peek() {
        if c.is_ascii_digit() {
            digits += 1;
            chars.next();
        } else {
            break;
        }
    }
    if digits == 0 || digits > 4 {
        return false;
    }
    let rest: String = chars.collect();
    let rest = rest.trim();
    if rest.is_empty() {
        return true;
    }
    static RE_END_LABEL: OnceLock<Regex> = OnceLock::new();
    let end_label = re_cell(
        &RE_END_LABEL,
        r"(?i)^(?:END|FIN|FINAL|COMPLETE|完|完结|終|全|合集|全集)$",
    );
    if end_label.is_match(rest) {
        return true;
    }
    if rest.starts_with('.') && rest.len() == 2 && rest[1..].chars().all(|c| c.is_ascii_digit()) {
        return true;
    }
    if rest.starts_with('v') || rest.starts_with('V') {
        return rest[1..].chars().all(|c| c.is_ascii_digit()) && !rest[1..].is_empty();
    }
    if let Some((a, b)) = rest.split_once('-').or_else(|| rest.split_once('~')) {
        let a = a.trim().trim_end_matches(['v', 'V']);
        let _ = a;
        let b = b
            .trim()
            .trim_end_matches("合集")
            .trim_end_matches("全集")
            .trim_end_matches('全')
            .trim_end_matches('完');
        let b_core = b.trim_end_matches(|c: char| c.is_ascii_alphabetic()).trim();
        return !b_core.is_empty() && b_core.chars().all(|c| c.is_ascii_digit());
    }
    rest == "合集" || rest == "全集"
}

fn bracket_is_group_cue(content: &str) -> bool {
    let s = content.trim();
    if s.is_empty() {
        return false;
    }
    if s.chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        && s.chars().any(|c| c.is_ascii_alphabetic())
        && s.len() <= 24
        && !bracket_is_technical(s)
    {
        return true;
    }
    if s.contains("字幕组")
        || s.contains("字幕組")
        || s.contains("字幕")
        || s.contains("压制")
        || s.contains("壓制")
        || s.contains("论坛")
        || s.contains("論壇")
        || s.contains("发布")
        || s.contains("搬运")
        || s.contains("资源")
        || s.contains("组")
        || s.contains("組")
        || s.contains("http")
        || s.contains("www.")
    {
        return true;
    }
    false
}

fn bracket_is_technical(content: &str) -> bool {
    let s = content.trim();
    if s.is_empty() {
        return true;
    }
    let lower = s.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "1080p"
            | "2160p"
            | "4k"
            | "uhd"
            | "720p"
            | "480p"
            | "hdr"
            | "hdr10"
            | "hdr10+"
            | "dv"
            | "dovi"
            | "hlg"
            | "x264"
            | "x265"
            | "h264"
            | "h265"
            | "hevc"
            | "avc"
            | "av1"
            | "flac"
            | "aac"
            | "ac3"
            | "eac3"
            | "ddp"
            | "truehd"
            | "atmos"
            | "opus"
            | "mp3"
            | "10bit"
            | "ma10p"
            | "hi10p"
            | "60fps"
            | "2audio"
            | "bluray"
            | "dvd"
            | "原盘"
            | "更新"
            | "最新电影"
            | "web-dl"
            | "webrip"
            | "bdrip"
            | "remux"
            | "hdtv"
            | "蓝光"
            | "高清"
            | "超清"
            | "中字"
            | "国语中字"
    ) {
        return true;
    }
    // Hex checksum / CRC tags.
    if s.len() >= 6 && s.chars().all(|c| c.is_ascii_hexdigit()) {
        return true;
    }
    false
}

fn remainder_looks_like_title(remainder: &str) -> bool {
    let trimmed = remainder
        .trim_start_matches(|c: char| c.is_whitespace() || matches!(c, '.' | '_' | '-' | '/'));
    if trimmed.is_empty() {
        return false;
    }
    if let Some(hit) = detect_numbering(trimmed) {
        if hit.start == 0 {
            return false;
        }
    }
    if let Some(pos) = find_release_start(trimmed) {
        if pos == 0 {
            return false;
        }
    }
    let first = trimmed.chars().next().unwrap();
    if first.is_ascii_digit()
        || matches!(first, '-' | '[' | '(' | '【' | '（' | '~' | '#' | '/' | '.')
    {
        return false;
    }
    let prefix: String = trimmed
        .chars()
        .take(2)
        .collect::<String>()
        .to_ascii_lowercase();
    if prefix == "s0" || prefix == "s1" || prefix == "s2" || prefix == "ep" {
        return false;
    }
    if trimmed.starts_with("第")
        && trimmed.chars().nth(1).is_some_and(|c| {
            c.is_ascii_digit()
                || "零〇一二两三四五六七八九十百壹贰貳叁參参肆伍陆陸柒捌玖拾佰兩".contains(c)
        })
    {
        return false;
    }
    true
}

/// Remove leading promo/group brackets, returning the remaining work string
/// and an optional release group extracted from the first bracket.
fn normalize_group_name(raw: &str) -> String {
    let trimmed = raw.trim();
    let mut out = trimmed.to_owned();
    if let Some(idx) = out.find(['★', '☆', '|', '｜']) {
        out.truncate(idx);
    }
    for cue in [
        "字幕组",
        "字幕組",
        "字幕社",
        "汉化组",
        "漢化組",
        "压制组",
        "壓制組",
        "发布组",
    ] {
        if let Some(idx) = out.find(cue) {
            out.truncate(idx + cue.len());
            break;
        }
    }
    out.trim().to_owned()
}

fn strip_leading_promo(input: &str) -> String {
    static RE_PROMO: OnceLock<Regex> = OnceLock::new();
    let re = re_cell(
        &RE_PROMO,
        r"(?i)^\s*(?:[★☆]\s*)?(?:\d{1,2}\s*月新番|新番|[一-龥]{1,2}新番)?[\s._-]*",
    );
    let mut work = input.to_owned();
    for _ in 0..4 {
        let Some(m) = re.find(&work) else {
            break;
        };
        if m.start() == 0 && m.end() > work.len() - work.trim_start().len() {
            work = work[m.end()..].to_owned();
        } else if let Some(star) = work.find(['★', '☆']) {
            if star <= 2 {
                work = work[star + 1..].to_owned();
                continue;
            }
            break;
        } else {
            break;
        }
    }
    work
}

fn next_bracket_content(rest: &str) -> Option<&str> {
    let trimmed = rest.trim_start();
    let first = trimmed.chars().next()?;
    let close = match first {
        '[' => ']',
        '【' => '】',
        _ => return None,
    };
    let after_open = &trimmed[first.len_utf8()..];
    let idx = after_open.find(close)?;
    Some(&after_open[..idx])
}

fn bracket_content_is_text(content: &str) -> bool {
    let s = content.trim();
    if s.is_empty()
        || bracket_is_episode_like(s)
        || bracket_is_technical(s)
        || s.chars().all(|c| c.is_ascii_digit())
        || matches!(
            s.to_ascii_lowercase().as_str(),
            "ova" | "oad" | "sp" | "ncop" | "nced" | "creditless" | "menu"
        )
    {
        return false;
    }
    if s.parse::<u32>().is_ok() {
        return false;
    }
    true
}

/// Remove leading promo/group brackets, returning the remaining work string
/// and an optional release group extracted from the first group bracket.
pub(crate) fn strip_leading_groups(input: &str) -> (String, Option<String>) {
    let maybe_promo = |s: &str| s.contains('★') || s.contains('☆') || s.contains("新番");
    let mut work = if maybe_promo(input) {
        strip_leading_promo(input)
    } else {
        input.to_owned()
    };
    let mut group: Option<String> = None;
    for _ in 0..10 {
        if maybe_promo(&work) {
            let promo = strip_leading_promo(&work);
            if promo != work {
                work = promo;
                continue;
            }
        }
        let trimmed_start = work.len() - work.trim_start().len();
        let rest = &work[trimmed_start..];
        let Some(first) = rest.chars().next() else {
            break;
        };
        let (open, close) = match first {
            '[' => ('[', ']'),
            '【' => ('【', '】'),
            _ => break,
        };
        let _ = open;
        let Some(close_idx) = rest.find(close) else {
            break;
        };
        let content = &rest[first.len_utf8()..close_idx];
        let after = &rest[close_idx + close.len_utf8()..];
        let full_end = trimmed_start + close_idx + close.len_utf8();

        if content.trim().is_empty() {
            work = format!("{}{}", &work[..trimmed_start], &work[full_end..]);
            continue;
        }
        let trimmed_content = content.trim();
        if bracket_is_episode_like(trimmed_content) {
            break;
        }
        if trimmed_content.chars().all(|c| c.is_ascii_digit()) {
            // Preserve brackets for both the bracket-episode matcher and the
            // year extractor (`[2019]`).
            break;
        }
        if bracket_is_technical(trimmed_content) {
            work = format!("{}{}", &work[..trimmed_start], &work[full_end..]);
            continue;
        }
        let next_bracket = next_bracket_content(after);
        let mut looked_ahead_group = false;
        if let Some(next) = next_bracket {
            if bracket_content_is_text(next) && !bracket_is_group_cue(trimmed_content) {
                looked_ahead_group = true;
            }
        }
        let after_title_start = after
            .trim_start_matches(|c: char| c.is_whitespace() || matches!(c, '.' | '_' | '-' | '/'));
        let bilingual_title_bracket = contains_han(trimmed_content)
            && !bracket_is_group_cue(trimmed_content)
            && after_title_start
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphabetic());
        if bilingual_title_bracket {
            work = format!(
                "{} {} {}",
                &work[..trimmed_start],
                trimmed_content,
                &work[full_end..]
            );
            continue;
        }
        if bracket_is_group_cue(trimmed_content)
            || looked_ahead_group
            || remainder_looks_like_title(after)
        {
            let is_site = trimmed_content.contains("www.")
                || trimmed_content.contains("http")
                || trimmed_content.contains(".com")
                || trimmed_content.contains(".net")
                || trimmed_content.contains(".org")
                || trimmed_content.contains(".test")
                || trimmed_content.contains(".invalid");
            let is_promo = matches!(
                trimmed_content,
                "宣传"
                    | "预告"
                    | "花絮"
                    | "幕后"
                    | "特典"
                    | "预告片"
                    | "片段"
                    | "动漫"
                    | "动画"
                    | "电影"
                    | "电视剧"
                    | "剧集"
                    | "综艺"
                    | "高清"
                    | "4K"
                    | "1080p"
                    | "2160p"
            );
            if group.is_none() && !is_site && !is_promo {
                let normalized = normalize_group_name(trimmed_content);
                if !normalized.is_empty() {
                    group = Some(normalized);
                }
            }
            work = format!("{}{}", &work[..trimmed_start], &work[full_end..]);
            continue;
        }
        // The bracket contains the title itself; keep its content and strip
        // the bracket characters.
        work = format!(
            "{} {} {}",
            &work[..trimmed_start],
            trimmed_content,
            &work[full_end..]
        );
        break;
    }
    (work, group)
}
