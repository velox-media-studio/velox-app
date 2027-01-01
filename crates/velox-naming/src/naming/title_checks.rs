use std::sync::OnceLock;

use regex::Regex;

use super::folder_prefix::fold_key;
use super::tokens::{normalize_spaces, re_cell};
use super::Numbering;

pub(crate) fn is_pure_numeric_title(title: &str) -> bool {
    let t = title.trim();
    !t.is_empty() && t.chars().all(|c| c.is_ascii_digit())
}

pub(crate) fn is_suspicious_title(title: &str) -> bool {
    let t = normalize_spaces(title.trim());
    if t.is_empty() {
        return true;
    }
    if t.chars().any(|c| c.is_ascii_digit()) {
        if is_pure_numeric_title(&t) {
            return true;
        }
        static RE_DATE: OnceLock<Regex> = OnceLock::new();
        let date_re = re_cell(
            &RE_DATE,
            r"^(?:(?:19|20)\d{2}[-./年]\d{1,2}(?:[-./月]\d{1,2})?日?|\d{1,2}[-./月]\d{1,2}日?)$",
        );
        if date_re.is_match(&t) {
            return true;
        }
        static RE_SE: OnceLock<Regex> = OnceLock::new();
        let se_re = re_cell(
            &RE_SE,
            r"(?i)^[\[\(]?S\d{1,2}[ ._-]?E\d{1,4}(?:[ ._-]?E?\d{1,4})*(?:[ ._-]?(?:END|FIN|COMPLETE|完|全集))?[\]\)]?$",
        );
        if se_re.is_match(&t) {
            return true;
        }
        static RE_EP: OnceLock<Regex> = OnceLock::new();
        let ep_re = re_cell(&RE_EP, r"(?i)^(?:EP?|S)\s*[ ._-]?\d{1,4}$");
        if ep_re.is_match(&t) {
            return true;
        }
        static RE_STRUCT: OnceLock<Regex> = OnceLock::new();
        let struct_re = re_cell(
            &RE_STRUCT,
            r"(?i)^(?:disc|disk|cd|dvd|bd|part|pt|ep|episode|season|series|vol|volume|s)\s*\d{1,3}$",
        );
        if struct_re.is_match(&t) {
            return true;
        }
        static RE_CN_NUM: OnceLock<Regex> = OnceLock::new();
        let cn_num_re = re_cell(
            &RE_CN_NUM,
            r"^(?:第\s*)?\d{1,3}\s*(?:碟|集|话|話|期|季|部|卷|章|回)$",
        );
        if cn_num_re.is_match(&t) {
            return true;
        }
        static RE_TECH: OnceLock<Regex> = OnceLock::new();
        let tech_re = re_cell(
            &RE_TECH,
            r"(?i)^(?:\d{3,4}[pi]|4k|uhd|hdr10\+?|hdr|dv|dovi|hlg|x264|x265|h\.?264|h\.?265|hevc|avc|av1|aac|flac|ac3|eac3|ddp|dts|atmos|truehd|opus|mp3|10bit|ma10p|hi10p|60fps|web-?dl|webrip|bdrip|brrip|blu-?ray|remux|hdtv|hdtvrip|dvdrip)$",
        );
        if tech_re.is_match(&t) {
            return true;
        }
    }
    if t.bytes().any(|b| b.is_ascii_alphabetic()) {
        static RE_ROLE: OnceLock<Regex> = OnceLock::new();
        let role_re = re_cell(
            &RE_ROLE,
            r"(?i)^(?:ova|oad|sp|sps|special|specials|extra|extras|bonus|featurettes?|trailers?|samples?|making[ ._-]?of|behind[ ._-]?the[ ._-]?scenes|deleted[ ._-]?scenes)\s*\d{0,3}$",
        );
        if role_re.is_match(&t) {
            return true;
        }
    }
    static RE_ROLE_CN: OnceLock<Regex> = OnceLock::new();
    let role_cn_re = re_cell(
        &RE_ROLE_CN,
        r"^(?:特典映像|映像特典|特典|特典影像|花絮|幕后|预告|预告片|特报|番外篇?|特别篇|特別篇|总集篇|先导片?|特辑|制作特辑|メイキング)\s*\d{0,3}$",
    );
    if role_cn_re.is_match(&t) {
        return true;
    }
    [
        "正片",
        "movie",
        "movies",
        "film",
        "video",
        "mv",
        "untitled",
        "未命名",
    ]
    .iter()
    .any(|w| t.eq_ignore_ascii_case(w))
}

pub(crate) fn title_keys_contain(a: &str, b: &str) -> bool {
    if a.trim() == b.trim() {
        return true;
    }
    let ka = fold_key(a);
    let kb = fold_key(b);
    if ka.is_empty() || kb.is_empty() {
        return false;
    }
    ka.contains(&kb) || kb.contains(&ka)
}

pub(crate) fn has_episode_number(numbering: &Numbering) -> bool {
    match numbering {
        Numbering::Season { episodes, .. } | Numbering::Running { episodes } => {
            !episodes.is_empty()
        }
        Numbering::Date { issue, .. } | Numbering::MonthDay { issue, .. } => issue.is_some(),
        _ => false,
    }
}
