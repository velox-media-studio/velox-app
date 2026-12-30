/// Normalize a language tag to a short ISO 639-1 based tag where possible.
///
/// Three-letter bibliographic/terminologic codes are converted to their
/// two-letter equivalents (`chi`/`zho` -> `zh`, `jpn` -> `ja`, `eng` -> `en`).
/// `yue` is intentionally preserved. Script and region subtags are kept with
/// canonical case (`zh-Hans`, `zh-Hant-HK`). `und` and empty values map to
/// `None`.
///
/// Matroska specifies a default of `eng` when `Language` is absent, but files
/// that omit it are frequently not English. Per the probe contract an omitted
/// Matroska language is therefore reported as unknown, not guessed as English.
pub(crate) fn normalize_language(raw: &str) -> Option<String> {
    let first = raw.split(',').next().unwrap_or("").trim();
    if first.is_empty() {
        return None;
    }
    let normalized_sep = first.replace('_', "-");
    let mut parts = normalized_sep.split('-').filter(|s| !s.is_empty());
    let first_part = parts.next()?;
    if first_part.eq_ignore_ascii_case("und") || first_part.eq_ignore_ascii_case("zxx") {
        return None;
    }
    let mut out: Vec<String> = Vec::new();
    let primary = two_letter_or_keep(first_part);
    out.push(primary);
    for part in parts {
        if part.len() == 4 && part.chars().all(|c| c.is_ascii_alphabetic()) {
            let mut chars = part.chars();
            let mut s = String::new();
            if let Some(c) = chars.next() {
                s.push(c.to_ascii_uppercase());
            }
            for c in chars {
                s.push(c.to_ascii_lowercase());
            }
            out.push(s);
        } else if part.len() == 2 && part.chars().all(|c| c.is_ascii_alphabetic()) {
            out.push(part.to_ascii_uppercase());
        } else if part.len() == 3 && part.chars().all(|c| c.is_ascii_digit()) {
            out.push(part.to_string());
        } else if part.chars().all(|c| c.is_ascii_alphanumeric()) {
            out.push(part.to_ascii_lowercase());
        }
    }
    Some(out.join("-"))
}

fn two_letter_or_keep(code: &str) -> String {
    if code.len() == 2 && code.chars().all(|c| c.is_ascii_alphabetic()) {
        return code.to_ascii_lowercase();
    }
    let lower = code.to_ascii_lowercase();
    match lower.as_str() {
        "alb" | "sqi" => "sq",
        "arm" | "hye" => "hy",
        "baq" | "eus" => "eu",
        "bur" | "mya" => "my",
        "chi" | "zho" => "zh",
        "cze" | "ces" => "cs",
        "dut" | "nld" => "nl",
        "fre" | "fra" => "fr",
        "geo" | "kat" => "ka",
        "ger" | "deu" => "de",
        "gre" | "ell" => "el",
        "ice" | "isl" => "is",
        "mac" | "mkd" => "mk",
        "mao" | "mri" => "mi",
        "may" | "msa" => "ms",
        "per" | "fas" => "fa",
        "rum" | "ron" => "ro",
        "slo" | "slk" => "sk",
        "tib" | "bod" => "bo",
        "wel" | "cym" => "cy",
        "eng" => "en",
        "jpn" => "ja",
        "kor" => "ko",
        "spa" => "es",
        "ita" => "it",
        "por" => "pt",
        "rus" => "ru",
        "ara" => "ar",
        "hin" => "hi",
        "ben" => "bn",
        "tam" => "ta",
        "tel" => "te",
        "mar" => "mr",
        "guj" => "gu",
        "kan" => "kn",
        "mal" => "ml",
        "pan" => "pa",
        "urd" => "ur",
        "tha" => "th",
        "vie" => "vi",
        "ind" => "id",
        "tgl" => "tl",
        "pol" => "pl",
        "tur" => "tr",
        "ukr" => "uk",
        "bel" => "be",
        "bul" => "bg",
        "srp" => "sr",
        "hrv" => "hr",
        "slv" => "sl",
        "hun" => "hu",
        "swe" => "sv",
        "nor" => "no",
        "dan" => "da",
        "fin" => "fi",
        "lit" => "lt",
        "lav" => "lv",
        "est" => "et",
        "heb" => "he",
        "yue" => "yue",
        "cmn" => "zh",
        _ => return lower,
    }
    .to_string()
}

/// Decode the 15-bit packed ISO 639-2 code in an MP4 `mdhd` box.
pub(crate) fn decode_mp4_language(packed: u16) -> Option<String> {
    if packed == 0 {
        return None;
    }
    let c0 = ((packed >> 10) & 0x1f) as u8 + 0x60;
    let c1 = ((packed >> 5) & 0x1f) as u8 + 0x60;
    let c2 = (packed & 0x1f) as u8 + 0x60;
    let s = [c0, c1, c2];
    if !s.iter().all(|b| b.is_ascii_lowercase()) {
        return None;
    }
    let raw = std::str::from_utf8(&s).ok()?;
    normalize_language(raw)
}

pub(crate) fn language_is_chinese(lang: Option<&str>) -> bool {
    match lang {
        Some(s) => {
            let l = s.to_ascii_lowercase();
            l == "zh"
                || l.starts_with("zh-")
                || l == "chi"
                || l == "zho"
                || l == "cmn"
                || l == "yue"
                || l.starts_with("yue-")
        }
        None => false,
    }
}

pub(crate) fn language_is_english(lang: Option<&str>) -> bool {
    match lang {
        Some(s) => {
            let l = s.to_ascii_lowercase();
            l == "en" || l.starts_with("en-") || l == "eng"
        }
        None => false,
    }
}
