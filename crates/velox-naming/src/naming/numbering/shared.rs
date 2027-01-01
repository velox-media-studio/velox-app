use super::*;

pub(crate) fn prev_boundary_ok(s: &str, pos: usize) -> bool {
    match s[..pos].chars().next_back() {
        None => true,
        Some(c) => !c.is_ascii_alphanumeric(),
    }
}

pub(crate) fn expand_range(last: u32, target: u32, episodes: &mut Vec<u32>) {
    if target == last {
        return;
    }
    if target > last && target - last <= 500 {
        for n in (last + 1)..=target {
            episodes.push(n);
        }
    } else {
        episodes.push(target);
    }
}

pub(crate) fn contains_year_token(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let start = i;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            if i - start == 4 {
                if let Ok(v) = text[start..i].parse::<u32>() {
                    if is_year_number(v) {
                        return true;
                    }
                }
            }
        } else {
            i += 1;
        }
    }
    false
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct DateHit {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub start: usize,
    pub end: usize,
}

pub(crate) fn valid_calendar_date(year: u32, month: u32, day: u32) -> bool {
    if !(1..=12).contains(&month) || day == 0 {
        return false;
    }
    let leap = (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400);
    let max_day = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return false,
    };
    day <= max_day
}

pub(crate) fn parse_english_season_word(word: &str) -> Option<u32> {
    let w = word.trim().to_ascii_lowercase();
    let w = w
        .strip_suffix("first")
        .map(|_| "one")
        .or_else(|| w.strip_suffix("second").map(|_| "two"))
        .or_else(|| w.strip_suffix("third").map(|_| "three"))
        .or_else(|| w.strip_suffix("fourth").map(|_| "four"))
        .or_else(|| w.strip_suffix("fifth").map(|_| "five"))
        .or_else(|| w.strip_suffix("sixth").map(|_| "six"))
        .or_else(|| w.strip_suffix("seventh").map(|_| "seven"))
        .or_else(|| w.strip_suffix("eighth").map(|_| "eight"))
        .or_else(|| w.strip_suffix("ninth").map(|_| "nine"))
        .or_else(|| w.strip_suffix("tenth").map(|_| "ten"))
        .or_else(|| w.strip_suffix("eleventh").map(|_| "eleven"))
        .or_else(|| w.strip_suffix("twelfth").map(|_| "twelve"))
        .or_else(|| w.strip_suffix("thirteenth").map(|_| "thirteen"))
        .or_else(|| w.strip_suffix("fourteenth").map(|_| "fourteen"))
        .or_else(|| w.strip_suffix("fifteenth").map(|_| "fifteen"))
        .or_else(|| w.strip_suffix("sixteenth").map(|_| "sixteen"))
        .or_else(|| w.strip_suffix("seventeenth").map(|_| "seventeen"))
        .or_else(|| w.strip_suffix("eighteenth").map(|_| "eighteen"))
        .or_else(|| w.strip_suffix("nineteenth").map(|_| "nineteen"))
        .or_else(|| w.strip_suffix("twentieth").map(|_| "twenty"))
        .unwrap_or(w.as_str());
    let n = match w {
        "one" => 1,
        "two" => 2,
        "three" => 3,
        "four" => 4,
        "five" => 5,
        "six" => 6,
        "seven" => 7,
        "eight" => 8,
        "nine" => 9,
        "ten" => 10,
        "eleven" => 11,
        "twelve" => 12,
        "thirteen" => 13,
        "fourteen" => 14,
        "fifteen" => 15,
        "sixteen" => 16,
        "seventeen" => 17,
        "eighteen" => 18,
        "nineteen" => 19,
        "twenty" => 20,
        _ => word.parse::<u32>().ok()?,
    };
    if (1..=99).contains(&n) {
        Some(n)
    } else {
        None
    }
}
