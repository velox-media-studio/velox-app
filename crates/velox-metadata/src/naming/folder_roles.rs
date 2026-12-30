use std::sync::OnceLock;

use regex::Regex;

use super::tokens::re_cell;
use super::Numbering;

pub(crate) fn is_disc_part_folder(seg: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = re_cell(
        &RE,
        r"(?i)^(?:disc|disk|cd)[ ._-]*\d{1,3}$|^碟[ ._-]*\d{1,3}$|^第[ ._-]*\d{1,3}碟$",
    );
    re.is_match(seg.trim())
}

pub(crate) fn special_subfolder_label(seg: &str) -> Option<String> {
    let lower = seg.trim().to_ascii_lowercase();
    match lower.as_str() {
        "ova" => Some("OVA".to_owned()),
        "oad" => Some("OAD".to_owned()),
        "sp" => Some("SP".to_owned()),
        "番外" | "番外篇" => Some("番外".to_owned()),
        _ => None,
    }
}

pub(crate) fn convert_bare_special_folder(
    numbering: &mut Numbering,
    label: Option<&str>,
    bare_number: bool,
) -> bool {
    if !bare_number {
        return false;
    }
    let Some(label) = label else { return false };
    if label == "SP" {
        return false;
    }
    if let Numbering::Running { episodes } = numbering {
        if let Some(n) = episodes.first().copied() {
            *numbering = Numbering::Special {
                number: Some(n),
                label: label.to_owned(),
            };
            return true;
        }
    }
    false
}
