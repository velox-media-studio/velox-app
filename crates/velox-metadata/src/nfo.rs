//! Tolerant parser for local XML NFO files and converter to scrape structs.

use encoding_rs::{Encoding, GB18030, UTF_16BE, UTF_16LE, UTF_8};
use quick_xml::events::Event;
use quick_xml::Reader;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use thiserror::Error;
use velox_model::library::{CreditInput, EpisodeScrape, MovieScrape, SeasonScrape, ShowScrape};

const MAX_NFO_BYTES: usize = 8 * 1024 * 1024;

#[derive(Debug, Error)]
pub enum NfoError {
    #[error("invalid NFO XML: {0}")]
    Xml(String),
    #[error("unsupported or invalid NFO text encoding")]
    Encoding,
    #[error("NFO file is empty or has no recognized content")]
    Empty,
}

/// Root element kind of an NFO document.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum NfoRootKind {
    Movie,
    Show,
    Season,
    Episode,
}

/// One actor entry in an NFO file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NfoActor {
    pub name: String,
    pub role: Option<String>,
    pub order: Option<u32>,
}

/// Parsed NFO metadata. Missing fields stay `None` or empty.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct NfoMetadata {
    pub kind: Option<NfoRootKind>,
    pub title: Option<String>,
    pub original_title: Option<String>,
    pub sort_title: Option<String>,
    pub plot: Option<String>,
    pub year: Option<u16>,
    pub premiered: Option<String>,
    pub runtime_minutes: Option<u32>,
    pub rating: Option<f64>,
    pub genres: Vec<String>,
    pub tmdb_id: Option<u64>,
    /// TMDB show id parsed from a `/tv/<id>/season/.../episode/...` URL.
    pub show_tmdb_id: Option<u64>,
    pub imdb_id: Option<String>,
    pub tvdb_id: Option<u64>,
    pub season: Option<u32>,
    pub episode: Option<u32>,
    pub season_name: Option<String>,
    pub show_title: Option<String>,
    pub actors: Vec<NfoActor>,
    pub directors: Vec<String>,
    pub writers: Vec<String>,
}

impl NfoMetadata {
    /// Builds a `MovieScrape`, leaving absent fields empty.
    pub fn to_movie_scrape(&self) -> MovieScrape {
        MovieScrape {
            title: self.title.clone().unwrap_or_default(),
            original_title: self.original_title.clone(),
            sort_title: self.sort_title.clone(),
            year: self.year,
            overview: self.plot.clone(),
            runtime_ms: self.runtime_minutes.map(|minutes| minutes as u64 * 60_000),
            rating: self.rating,
            genres: self.genres.clone(),
            tmdb_id: self.tmdb_id,
            imdb_id: self.imdb_id.clone(),
            people: self.credit_inputs(),
            images: Vec::new(),
        }
    }

    /// Builds a `ShowScrape`, leaving absent fields empty.
    pub fn to_show_scrape(&self) -> ShowScrape {
        ShowScrape {
            title: self.title.clone().unwrap_or_default(),
            original_title: self.original_title.clone(),
            sort_title: self.sort_title.clone(),
            year: self.year,
            overview: self.plot.clone(),
            rating: self.rating,
            genres: self.genres.clone(),
            tmdb_id: self.tmdb_id,
            imdb_id: self.imdb_id.clone(),
            people: self.credit_inputs(),
            images: Vec::new(),
        }
    }

    /// Builds a `SeasonScrape` using the season number supplied by the caller.
    pub fn to_season_scrape(&self, season_number: u32) -> SeasonScrape {
        SeasonScrape {
            season_number,
            title: self.season_name.clone().or_else(|| self.title.clone()),
            overview: self.plot.clone(),
            images: Vec::new(),
        }
    }

    /// Builds an `EpisodeScrape` using the episode number supplied by the caller.
    pub fn to_episode_scrape(&self, episode_number: u32) -> EpisodeScrape {
        EpisodeScrape {
            episode_number,
            title: self.title.clone().unwrap_or_default(),
            original_title: self.original_title.clone(),
            overview: self.plot.clone(),
            runtime_ms: self.runtime_minutes.map(|minutes| minutes as u64 * 60_000),
            rating: self.rating,
            tmdb_id: self.tmdb_id,
            people: self.credit_inputs(),
            images: Vec::new(),
        }
    }

    fn credit_inputs(&self) -> Vec<CreditInput> {
        let mut out = Vec::new();
        let mut cast_seen = HashSet::new();
        let mut crew_seen = HashSet::new();
        for (index, actor) in self.actors.iter().enumerate() {
            let name = actor.name.trim();
            if name.is_empty() || !cast_seen.insert(name.to_lowercase()) {
                continue;
            }
            out.push(CreditInput {
                name: name.to_string(),
                tmdb_id: None,
                role: "cast".to_string(),
                department: None,
                character: actor
                    .role
                    .as_deref()
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .map(str::to_string),
                order: actor.order.unwrap_or(index as u32) as i64,
            });
        }
        let mut order = out.len() as i64;
        for (department, names) in [("Directing", &self.directors), ("Writing", &self.writers)] {
            for name in names {
                let name = name.trim();
                if name.is_empty() || !crew_seen.insert(name.to_lowercase()) {
                    continue;
                }
                out.push(CreditInput {
                    name: name.to_string(),
                    tmdb_id: None,
                    role: "crew".to_string(),
                    department: Some(department.to_string()),
                    character: None,
                    order,
                });
                order += 1;
            }
        }
        out
    }
}

/// Parses the first document from an NFO XML string.
pub fn parse_nfo_xml(xml: &str) -> Result<NfoMetadata, NfoError> {
    let mut docs = parse_nfo_documents(xml)?;
    if docs.is_empty() {
        return Err(NfoError::Empty);
    }
    Ok(docs.remove(0))
}

/// Parses all NFO documents in a string. A file may contain multiple
/// `<episodedetails>` roots, or a single URL line instead of XML.
pub fn parse_nfo_documents(xml: &str) -> Result<Vec<NfoMetadata>, NfoError> {
    let text = xml.trim_start_matches('\u{feff}').trim();
    if text.is_empty() {
        return Err(NfoError::Empty);
    }
    let urls = extract_urls(text);
    if !text.contains('<') {
        if urls.is_empty() {
            return Err(NfoError::Xml("no XML element found".into()));
        }
        let mut meta = NfoMetadata::default();
        for url in urls {
            apply_url_metadata(&mut meta, &url);
        }
        return Ok(vec![meta]);
    }

    let sanitized = sanitize_xml(text);
    let mut docs = parse_xml_documents(&sanitized)?;
    if docs.is_empty() {
        if urls.is_empty() {
            return Err(NfoError::Xml("no recognized root element".into()));
        }
        let mut meta = NfoMetadata::default();
        for url in urls {
            apply_url_metadata(&mut meta, &url);
        }
        return Ok(vec![meta]);
    }
    if !urls.is_empty() {
        for doc in &mut docs {
            for url in &urls {
                apply_url_metadata(doc, url);
            }
        }
    }
    Ok(docs)
}

/// Detects encoding from BOM/XML declaration and parses all NFO documents.
pub fn parse_nfo_bytes(bytes: &[u8]) -> Result<Vec<NfoMetadata>, NfoError> {
    let text = decode_nfo_bytes(bytes)?;
    parse_nfo_documents(&text)
}

fn decode_with(encoding: &'static Encoding, bytes: &[u8]) -> String {
    let (decoded, _, _) = encoding.decode(bytes);
    let mut text = decoded.into_owned();
    if text.starts_with('\u{feff}') {
        text.remove(0);
    }
    text
}

fn decode_nfo_bytes(bytes: &[u8]) -> Result<String, NfoError> {
    if bytes.is_empty() {
        return Err(NfoError::Empty);
    }
    if bytes.len() > MAX_NFO_BYTES {
        return Err(NfoError::Encoding);
    }
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return Ok(decode_with(UTF_8, &bytes[3..]));
    }
    if bytes.starts_with(&[0xFF, 0xFE]) {
        return Ok(decode_with(UTF_16LE, &bytes[2..]));
    }
    if bytes.starts_with(&[0xFE, 0xFF]) {
        return Ok(decode_with(UTF_16BE, &bytes[2..]));
    }

    // UTF-16 without BOM is recognizable by alternating NUL bytes.
    let probe_len = bytes.len().min(400);
    let sample = &bytes[..probe_len];
    let even_nuls = sample.iter().step_by(2).filter(|&&byte| byte == 0).count();
    let odd_nuls = sample
        .iter()
        .skip(1)
        .step_by(2)
        .filter(|&&byte| byte == 0)
        .count();
    if sample.len() >= 4 {
        if odd_nuls > sample.len() / 10 && odd_nuls > even_nuls * 3 {
            return Ok(decode_with(UTF_16LE, bytes));
        }
        if even_nuls > sample.len() / 10 && even_nuls > odd_nuls * 3 {
            return Ok(decode_with(UTF_16BE, bytes));
        }
    }

    let declaration = scan_xml_declaration(bytes);
    if let Some(label) = declaration {
        let normalized = match label.to_ascii_lowercase().as_str() {
            "utf8" | "utf-8" => Some(UTF_8),
            "utf16le" | "utf-16le" => Some(UTF_16LE),
            "utf16be" | "utf-16be" => Some(UTF_16BE),
            "gb2312" | "gbk" | "gb18030" => Some(GB18030),
            _ => Encoding::for_label(label.as_bytes()),
        };
        let Some(encoding) = normalized else {
            return Err(NfoError::Encoding);
        };
        if encoding == UTF_8 {
            if let Ok(text) = std::str::from_utf8(bytes) {
                return Ok(text.trim_start_matches('\u{feff}').to_string());
            }
            // A file declared as UTF-8 may actually be GB18030. Use GB18030
            // when it decodes cleanly, otherwise fall back to lossy UTF-8.
            let (decoded, _, had_errors) = GB18030.decode(bytes);
            if !had_errors {
                return Ok(decoded.into_owned());
            }
            return Ok(String::from_utf8_lossy(bytes).into_owned());
        }
        return Ok(decode_with(encoding, bytes));
    }

    match std::str::from_utf8(bytes) {
        Ok(text) => Ok(text.trim_start_matches('\u{feff}').to_string()),
        Err(_) => {
            let (decoded, _, had_errors) = GB18030.decode(bytes);
            if !had_errors {
                Ok(decoded.into_owned())
            } else {
                Ok(String::from_utf8_lossy(bytes).into_owned())
            }
        }
    }
}

fn scan_xml_declaration(bytes: &[u8]) -> Option<String> {
    let head_len = bytes.len().min(512);
    let head: String = bytes[..head_len]
        .iter()
        .map(|&byte| if byte < 128 { byte as char } else { ' ' })
        .collect();
    let lower = head.to_ascii_lowercase();
    let marker = "encoding";
    let mut search_from = 0;
    while let Some(index) = lower[search_from..].find(marker) {
        let start = search_from + index + marker.len();
        let rest = &head[start..];
        let trimmed = rest.trim_start();
        let skipped = rest.len() - trimmed.len();
        let after = &rest[skipped..];
        if let Some(after_eq) = after.strip_prefix('=') {
            let after_eq = after_eq.trim_start();
            let quote = after_eq.chars().next()?;
            if quote == '"' || quote == '\'' {
                let value_start = after_eq[quote.len_utf8()..].to_string();
                if let Some(end) = value_start.find(quote) {
                    return Some(value_start[..end].trim().to_string());
                }
            }
        }
        search_from = start;
    }
    None
}

fn extract_urls(text: &str) -> Vec<String> {
    let mut urls = Vec::new();
    for prefix in ["https://", "http://"] {
        let mut search_from = 0;
        while let Some(offset) = text[search_from..].find(prefix) {
            let start = search_from + offset;
            let rest = &text[start..];
            let end = rest
                .char_indices()
                .find(|(_, ch)| {
                    ch.is_whitespace() || matches!(ch, '<' | '>' | '"' | '\'' | ')' | ']' | '}')
                })
                .map(|(index, _)| index)
                .unwrap_or(rest.len());
            let mut cleaned = rest[..end].trim_end_matches(['.', ',', ';', ':']);
            if cleaned.is_empty() {
                break;
            }
            while cleaned.ends_with(')') || cleaned.ends_with(']') {
                cleaned = &cleaned[..cleaned.len() - 1];
            }
            if !cleaned.is_empty() && !urls.iter().any(|url| url == cleaned) {
                urls.push(cleaned.to_string());
            }
            search_from = start + prefix.len();
        }
    }
    urls
}

fn parse_number_after<'a>(text: &'a str, marker: &str) -> Option<&'a str> {
    let index = text.find(marker)?;
    let rest = &text[index + marker.len()..];
    let digits: String = rest
        .chars()
        .skip_while(|ch| *ch == '/' || *ch == '?')
        .take_while(|ch| ch.is_ascii_digit())
        .collect();
    if digits.is_empty() {
        None
    } else {
        let start = rest.find(&digits)?;
        Some(&rest[start..start + digits.len()])
    }
}

fn apply_url_metadata(meta: &mut NfoMetadata, url: &str) {
    let lower = url.to_ascii_lowercase();
    if lower.contains("themoviedb.org") || lower.contains("tmdb.org") {
        if let Some(id) = parse_number_after(url, "/movie/").and_then(|value| value.parse().ok()) {
            if meta.tmdb_id.is_none() {
                meta.tmdb_id = Some(id);
            }
            if meta.kind.is_none() {
                meta.kind = Some(NfoRootKind::Movie);
            }
        }
        if let Some(id) = parse_number_after(url, "/tv/").and_then(|value| value.parse().ok()) {
            let season = parse_number_after(url, "/season/").and_then(|value| value.parse().ok());
            let episode = parse_number_after(url, "/episode/").and_then(|value| value.parse().ok());
            let is_episode_url = season.is_some() || episode.is_some();
            if is_episode_url {
                if meta.show_tmdb_id.is_none() {
                    meta.show_tmdb_id = Some(id);
                }
                if meta.season.is_none() {
                    meta.season = season;
                }
                if meta.episode.is_none() {
                    meta.episode = episode;
                }
                if meta.kind.is_none() {
                    meta.kind = Some(NfoRootKind::Episode);
                }
            } else {
                if meta.kind == Some(NfoRootKind::Episode) {
                    if meta.show_tmdb_id.is_none() {
                        meta.show_tmdb_id = Some(id);
                    }
                } else if meta.tmdb_id.is_none() {
                    meta.tmdb_id = Some(id);
                }
                if meta.kind.is_none() {
                    meta.kind = Some(NfoRootKind::Show);
                }
            }
        }
    } else if lower.contains("imdb.com") {
        if let Some(index) = lower.find("/title/tt") {
            let digits_start = index + "/title/tt".len();
            let digits: String = url[digits_start..]
                .chars()
                .take_while(|ch| ch.is_ascii_digit())
                .collect();
            let next_is_alnum = url[digits_start + digits.len()..]
                .chars()
                .next()
                .is_some_and(|ch| ch.is_ascii_alphanumeric());
            if digits.len() >= 5 && !next_is_alnum && meta.imdb_id.is_none() {
                meta.imdb_id = Some(format!("tt{digits}"));
            }
        }
    } else if lower.contains("thetvdb.com") {
        if let Some(id) = parse_number_after(url, "id=").and_then(|value| value.parse().ok()) {
            if meta.tvdb_id.is_none() {
                meta.tvdb_id = Some(id);
            }
        }
    }
}

fn is_known_entity(name: &str) -> bool {
    matches!(name, "amp" | "lt" | "gt" | "quot" | "apos")
}

fn sanitize_xml(input: &str) -> String {
    let chars: Vec<char> = input.chars().collect();
    let mut out = String::with_capacity(input.len() + 16);
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if ch == '<' && chars[i..].starts_with(&['<', '!', '[', 'C', 'D', 'A', 'T', 'A', '[']) {
            // CDATA content is literal: copy it through unchanged.
            let end = (i + 9..chars.len().saturating_sub(2))
                .find(|&j| chars[j] == ']' && chars[j + 1] == ']' && chars[j + 2] == '>');
            if let Some(end) = end {
                out.extend(&chars[i..end + 3]);
                i = end + 3;
                continue;
            }
        }
        if ch == '&' {
            let rest: String = chars[i + 1..].iter().take(24).collect();
            let valid = if let Some(stripped) = rest.strip_prefix('#') {
                let mut iter = stripped.chars();
                match iter.next() {
                    Some('x') | Some('X') => {
                        let hex: String = iter.take_while(|c| c.is_ascii_hexdigit()).collect();
                        !hex.is_empty() && stripped[1 + hex.len()..].starts_with(';')
                    }
                    Some(_) => {
                        let digits: String = stripped
                            .chars()
                            .take_while(|c| c.is_ascii_digit())
                            .collect();
                        !digits.is_empty() && stripped[digits.len()..].starts_with(';')
                    }
                    None => false,
                }
            } else {
                let name: String = rest
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric())
                    .collect();
                !name.is_empty() && is_known_entity(&name) && rest[name.len()..].starts_with(';')
            };
            if valid {
                out.push('&');
            } else {
                out.push_str("&amp;");
            }
        } else if ch == '<' {
            let next = chars.get(i + 1).copied();
            let looks_like_tag = next.is_some_and(|next| {
                next.is_ascii_alphabetic() || matches!(next, '/' | '!' | '?' | '_')
            });
            if looks_like_tag {
                out.push('<');
            } else {
                out.push_str("&lt;");
            }
        } else {
            out.push(ch);
        }
        i += 1;
    }
    out
}

struct RatingEntry {
    name: Option<String>,
    max: f64,
    default: bool,
    value: f64,
}

struct RatingAttrs {
    name: Option<String>,
    max: f64,
    default: bool,
}

struct DocBuilder {
    root_name: String,
    kind: NfoRootKind,
    meta: NfoMetadata,
    ratings: Vec<RatingEntry>,
}

fn local_name(raw: &[u8]) -> String {
    let name = String::from_utf8_lossy(raw);
    let name = name.rsplit(':').next().unwrap_or(&name);
    name.to_ascii_lowercase()
}

/// Resolves one entity or character reference to the text it stands for.
/// Unknown references are kept as literal text, like the rest of the parser.
fn decode_general_ref(value: &quick_xml::events::BytesRef<'_>) -> String {
    if let Ok(Some(ch)) = value.resolve_char_ref() {
        return ch.to_string();
    }
    let name = value
        .decode()
        .map(|name| name.into_owned())
        .unwrap_or_default();
    match name.as_str() {
        "amp" => "&".to_string(),
        "lt" => "<".to_string(),
        "gt" => ">".to_string(),
        "quot" => "\"".to_string(),
        "apos" => "'".to_string(),
        _ => format!("&{name};"),
    }
}

fn attribute_value(element: &quick_xml::events::BytesStart<'_>, key: &str) -> Option<String> {
    for attr in element.attributes().flatten() {
        if local_name(attr.key.as_ref()) == key {
            if let Ok(value) = attr.normalized_value(quick_xml::XmlVersion::Implicit1_0) {
                return Some(value.trim().to_string());
            }
        }
    }
    None
}

fn is_scalar_field(name: &str) -> bool {
    matches!(
        name,
        "title"
            | "originaltitle"
            | "sorttitle"
            | "plot"
            | "outline"
            | "overview"
            | "year"
            | "premiered"
            | "aired"
            | "releasedate"
            | "date"
            | "runtime"
            | "genre"
            | "uniqueid"
            | "tmdbid"
            | "imdbid"
            | "imdb"
            | "tvdbid"
            | "id"
            | "season"
            | "seasonnumber"
            | "episode"
            | "episodenumber"
            | "seasonname"
            | "showtitle"
            | "director"
            | "credits"
            | "writer"
    )
}

fn parse_xml_documents(xml: &str) -> Result<Vec<NfoMetadata>, NfoError> {
    let mut reader = Reader::from_str(xml);
    // Whitespace must survive event boundaries: a field's text can be split
    // around CDATA sections and entity references. The whole value is trimmed
    // once, when the element ends.
    reader.config_mut().trim_text(false);
    reader.config_mut().check_end_names = false;
    reader.config_mut().allow_unmatched_ends = true;
    reader.config_mut().expand_empty_elements = false;

    let mut docs = Vec::new();
    let mut current: Option<DocBuilder> = None;
    let mut stack: Vec<String> = Vec::new();
    let mut text = String::new();
    let mut actor: Option<NfoActor> = None;
    let mut uniqueid_type: Option<String> = None;
    let mut rating_attrs: Option<RatingAttrs> = None;
    let mut parse_error: Option<String> = None;

    let flush_scalar = |doc: &mut DocBuilder,
                        stack: &[String],
                        name: &str,
                        value: &str,
                        uniqueid_type: &mut Option<String>,
                        rating_attrs: &mut Option<RatingAttrs>| {
        let value = value.trim();
        let in_ratings = stack.iter().any(|item| item == "ratings");
        if in_ratings {
            match name {
                "value" => {
                    if let Some(attrs) = rating_attrs.as_ref() {
                        if let Ok(raw) = value.parse::<f64>() {
                            doc.ratings.push(RatingEntry {
                                name: attrs.name.clone(),
                                max: attrs.max,
                                default: attrs.default,
                                value: raw,
                            });
                        }
                    }
                }
                "rating" => {
                    if let Some(attrs) = rating_attrs.take() {
                        if !value.is_empty() {
                            if let Ok(raw) = value.parse::<f64>() {
                                doc.ratings.push(RatingEntry {
                                    name: attrs.name,
                                    max: attrs.max,
                                    default: attrs.default,
                                    value: raw,
                                });
                            }
                        }
                    }
                }
                _ => {}
            }
            return;
        }
        if stack.len() != 2 {
            return;
        }
        match name {
            "title" => set_if_some(&mut doc.meta.title, non_empty_string(value)),
            "originaltitle" => set_if_some(&mut doc.meta.original_title, non_empty_string(value)),
            "sorttitle" => set_if_some(&mut doc.meta.sort_title, non_empty_string(value)),
            "plot" => {
                if !value.is_empty() {
                    doc.meta.plot = Some(value.to_string());
                }
            }
            "outline" | "overview" => {
                if doc.meta.plot.is_none() && !value.is_empty() {
                    doc.meta.plot = Some(value.to_string());
                }
            }
            "year" => {
                if let Some(year) = parse_year(value) {
                    doc.meta.year = Some(year);
                }
            }
            "premiered" | "aired" | "releasedate" | "date" => {
                if !value.is_empty() {
                    if doc.meta.year.is_none() {
                        doc.meta.year = parse_year(value);
                    }
                    if doc.meta.premiered.is_none() {
                        doc.meta.premiered = Some(value.to_string());
                    }
                }
            }
            "runtime" => {
                if let Some(minutes) = parse_runtime_minutes(value) {
                    doc.meta.runtime_minutes = Some(minutes);
                }
            }
            "rating" => {
                if let Some(attrs) = rating_attrs.take() {
                    if !value.is_empty() {
                        if let Ok(raw) = value.parse::<f64>() {
                            doc.ratings.push(RatingEntry {
                                name: attrs.name,
                                max: attrs.max,
                                default: attrs.default,
                                value: raw,
                            });
                        }
                    }
                } else if let Ok(raw) = value.parse::<f64>() {
                    doc.ratings.push(RatingEntry {
                        name: None,
                        max: 10.0,
                        default: false,
                        value: raw,
                    });
                }
            }
            "genre" => {
                for genre in value.split(['/', '|', ',', '，']) {
                    let genre = genre.trim();
                    if !genre.is_empty()
                        && !doc
                            .meta
                            .genres
                            .iter()
                            .any(|item| item.eq_ignore_ascii_case(genre))
                    {
                        doc.meta.genres.push(genre.to_string());
                    }
                }
            }
            "uniqueid" => {
                let kind = uniqueid_type.take().unwrap_or_default();
                match kind.to_ascii_lowercase().as_str() {
                    "tmdb" => {
                        if let Ok(id) = value.parse::<u64>() {
                            if doc.meta.tmdb_id.is_none() {
                                doc.meta.tmdb_id = Some(id);
                            }
                        }
                    }
                    "tvdb" => {
                        if let Ok(id) = value.parse::<u64>() {
                            if doc.meta.tvdb_id.is_none() {
                                doc.meta.tvdb_id = Some(id);
                            }
                        }
                    }
                    "imdb" => {
                        if is_imdb_id(value) && doc.meta.imdb_id.is_none() {
                            doc.meta.imdb_id = Some(value.to_string());
                        }
                    }
                    "" if is_imdb_id(value) && doc.meta.imdb_id.is_none() => {
                        doc.meta.imdb_id = Some(value.to_string());
                    }
                    _ => {}
                }
            }
            "tmdbid" => {
                if let Ok(id) = value.parse::<u64>() {
                    doc.meta.tmdb_id = Some(id);
                }
            }
            "imdbid" | "imdb" => {
                if is_imdb_id(value) {
                    doc.meta.imdb_id = Some(value.to_string());
                }
            }
            "tvdbid" => {
                if let Ok(id) = value.parse::<u64>() {
                    doc.meta.tvdb_id = Some(id);
                }
            }
            "id" => {
                if is_imdb_id(value) && doc.meta.imdb_id.is_none() {
                    doc.meta.imdb_id = Some(value.to_string());
                }
            }
            "season" | "seasonnumber" => {
                if let Ok(number) = value.parse::<u32>() {
                    doc.meta.season = Some(number);
                }
            }
            "episode" | "episodenumber" => {
                if let Ok(number) = value.parse::<u32>() {
                    doc.meta.episode = Some(number);
                }
            }
            "seasonname" => set_if_some(&mut doc.meta.season_name, non_empty_string(value)),
            "showtitle" => set_if_some(&mut doc.meta.show_title, non_empty_string(value)),
            "name" if doc.kind == NfoRootKind::Season => {
                if doc.meta.season_name.is_none() {
                    doc.meta.season_name = non_empty_string(value);
                }
            }
            "director" if !value.is_empty() => doc.meta.directors.push(value.to_string()),
            "credits" | "writer" if !value.is_empty() => doc.meta.writers.push(value.to_string()),
            _ => {}
        }
    };

    loop {
        let mut buf = Vec::new();
        let event = match reader.read_event_into(&mut buf) {
            Ok(Event::Eof) => break,
            Ok(event) => event,
            Err(error) => {
                parse_error = Some(error.to_string());
                break;
            }
        };
        match event {
            Event::Start(element) => {
                let name = local_name(element.name().as_ref());
                if current.is_none() {
                    if let Some(kind) = root_kind(&name) {
                        current = Some(DocBuilder {
                            root_name: name.clone(),
                            kind,
                            meta: NfoMetadata {
                                kind: Some(kind),
                                ..Default::default()
                            },
                            ratings: Vec::new(),
                        });
                        stack.clear();
                        stack.push(name);
                        text.clear();
                    }
                } else if let Some(doc) = current.as_mut() {
                    // Tolerate an unclosed scalar tag before another tag.
                    if stack.len() > 1
                        && stack
                            .last()
                            .is_some_and(|last| is_scalar_field(last) && last != "rating")
                    {
                        let stack_before = stack.clone();
                        let unclosed = stack.pop().unwrap_or_default();
                        flush_scalar(
                            doc,
                            &stack_before,
                            &unclosed,
                            &text,
                            &mut uniqueid_type,
                            &mut rating_attrs,
                        );
                        text.clear();
                    }
                    let parent_is_root = stack.len() == 1;
                    if name == "actor" && parent_is_root {
                        actor = Some(NfoActor::default());
                    } else if name == "uniqueid" && parent_is_root {
                        uniqueid_type = attribute_value(&element, "type");
                    } else if name == "rating" {
                        let max = attribute_value(&element, "max")
                            .and_then(|value| value.parse::<f64>().ok())
                            .filter(|value| *value > 0.0)
                            .unwrap_or(10.0);
                        let default = attribute_value(&element, "default").is_some_and(|value| {
                            value.eq_ignore_ascii_case("true") || value == "1"
                        });
                        rating_attrs = Some(RatingAttrs {
                            name: attribute_value(&element, "name"),
                            max,
                            default,
                        });
                    }
                    stack.push(name);
                    text.clear();
                }
            }
            Event::Empty(element) => {
                let name = local_name(element.name().as_ref());
                if current.is_none() {
                    if let Some(kind) = root_kind(&name) {
                        docs.push(NfoMetadata {
                            kind: Some(kind),
                            ..Default::default()
                        });
                    }
                }
            }
            Event::Text(value) => {
                // Entity references arrive as separate `GeneralRef` events.
                let decoded = value
                    .decode()
                    .map(|text| text.into_owned())
                    .unwrap_or_default();
                if current.is_some() {
                    text.push_str(&decoded);
                }
            }
            Event::GeneralRef(value) => {
                if current.is_some() {
                    text.push_str(&decode_general_ref(&value));
                }
            }
            Event::CData(value) => {
                let decoded = String::from_utf8_lossy(value.as_ref()).into_owned();
                if current.is_some() {
                    text.push_str(&decoded);
                }
            }
            Event::End(element) => {
                let name = local_name(element.name().as_ref());
                if let Some(doc) = current.as_mut() {
                    let nested_same_name = stack.iter().skip(1).any(|item| item == &name);
                    if name == doc.root_name && !nested_same_name {
                        finish_doc(doc);
                        docs.push(doc.meta.clone());
                        current = None;
                        stack.clear();
                        actor = None;
                        uniqueid_type = None;
                        rating_attrs = None;
                        text.clear();
                        continue;
                    }
                    let value = text.trim().to_string();
                    if actor.is_some() && name == "actor" {
                        if let Some(finished) = actor.take() {
                            if !finished.name.trim().is_empty() {
                                doc.meta.actors.push(finished);
                            }
                        }
                    } else if actor.is_some() {
                        if let Some(actor_state) = actor.as_mut() {
                            match name.as_str() {
                                "name" => actor_state.name = value,
                                "role" => actor_state.role = non_empty_string(&value),
                                "order" => actor_state.order = value.parse().ok(),
                                _ => {}
                            }
                        }
                    } else {
                        let stack_for_scalar = stack.clone();
                        flush_scalar(
                            doc,
                            &stack_for_scalar,
                            &name,
                            &value,
                            &mut uniqueid_type,
                            &mut rating_attrs,
                        );
                    }
                    text.clear();
                }
                if stack.last().is_some_and(|item| item == &name) {
                    stack.pop();
                } else if let Some(index) = stack.iter().rposition(|item| item == &name) {
                    stack.truncate(index);
                }
            }
            Event::Decl(_) | Event::Comment(_) | Event::PI(_) | Event::DocType(_) => {}
            Event::Eof => break,
        }
    }

    if let Some(mut doc) = current {
        finish_doc(&mut doc);
        docs.push(doc.meta);
    }
    if docs.is_empty() {
        if let Some(error) = parse_error {
            return Err(NfoError::Xml(error));
        }
        return Err(NfoError::Xml("no recognized root element".into()));
    }
    Ok(docs)
}

fn finish_doc(doc: &mut DocBuilder) {
    doc.meta.rating = choose_rating(&doc.ratings);
    if doc.meta.kind.is_none() {
        doc.meta.kind = Some(doc.kind);
    }
    if doc.meta.kind == Some(NfoRootKind::Season) && doc.meta.season_name.is_none() {
        doc.meta.season_name = doc.meta.title.clone();
    }
}

fn choose_rating(ratings: &[RatingEntry]) -> Option<f64> {
    let rank = |entry: &RatingEntry| {
        if entry.default {
            0
        } else if entry
            .name
            .as_deref()
            .is_some_and(|name| name.to_ascii_lowercase().contains("tmdb"))
        {
            1
        } else if entry
            .name
            .as_deref()
            .is_some_and(|name| name.eq_ignore_ascii_case("imdb"))
        {
            2
        } else {
            3
        }
    };
    let entry = ratings
        .iter()
        .filter(|entry| entry.value.is_finite() && entry.value > 0.0 && entry.max > 0.0)
        .min_by_key(|entry| rank(entry))?;
    let converted = (entry.value / entry.max * 10.0).clamp(0.0, 10.0);
    (converted > 0.0).then_some(converted)
}

fn root_kind(name: &str) -> Option<NfoRootKind> {
    match name {
        "movie" => Some(NfoRootKind::Movie),
        "tvshow" => Some(NfoRootKind::Show),
        "season" => Some(NfoRootKind::Season),
        "episodedetails" | "episode" => Some(NfoRootKind::Episode),
        _ => None,
    }
}

fn set_if_some(target: &mut Option<String>, value: Option<String>) {
    if value.is_some() {
        *target = value;
    }
}

fn non_empty_string(value: &str) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn is_imdb_id(value: &str) -> bool {
    let trimmed = value.trim();
    let Some(rest) = trimmed.strip_prefix("tt") else {
        return false;
    };
    rest.len() >= 5 && rest.chars().all(|ch| ch.is_ascii_digit())
}

fn parse_year(value: &str) -> Option<u16> {
    let trimmed = value.trim();
    let digits: String = trimmed.chars().take(4).collect();
    if digits.len() != 4 || !digits.chars().all(|ch| ch.is_ascii_digit()) {
        return None;
    }
    let year: u16 = digits.parse().ok()?;
    (1000..=9999).contains(&year).then_some(year)
}

fn parse_runtime_minutes(value: &str) -> Option<u32> {
    let trimmed = value.trim().to_ascii_lowercase();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.contains(':') {
        let parts: Vec<u32> = trimmed
            .split(':')
            .map(|part| part.trim().parse::<u32>().ok())
            .collect::<Option<Vec<_>>>()?;
        return match parts.as_slice() {
            [hours, minutes] => Some(hours.saturating_mul(60).saturating_add(*minutes)),
            [hours, minutes, _seconds] => Some(hours.saturating_mul(60).saturating_add(*minutes)),
            _ => None,
        };
    }
    let chars: Vec<char> = trimmed.chars().collect();
    let mut total = 0u32;
    let mut found_unit = false;
    let mut index = 0;
    while index < chars.len() {
        if chars[index].is_ascii_digit() {
            let start = index;
            while index < chars.len() && chars[index].is_ascii_digit() {
                index += 1;
            }
            let number: u32 = chars[start..index]
                .iter()
                .collect::<String>()
                .parse()
                .ok()?;
            while index < chars.len() && chars[index].is_whitespace() {
                index += 1;
            }
            let unit_start = index;
            while index < chars.len() && chars[index].is_ascii_alphabetic() {
                index += 1;
            }
            let unit: String = chars[unit_start..index].iter().collect();
            if unit.starts_with('h') {
                total = total.saturating_add(number.saturating_mul(60));
                found_unit = true;
            } else if unit.starts_with('m') || unit.starts_with("min") {
                total = total.saturating_add(number);
                found_unit = true;
            } else if unit.starts_with('s') {
                found_unit = true;
            } else if !unit.is_empty() {
                return None;
            }
        } else {
            index += 1;
        }
    }
    if found_unit {
        Some(total)
    } else {
        let digits: String = trimmed
            .chars()
            .take_while(|ch| ch.is_ascii_digit())
            .collect();
        if digits.is_empty() {
            None
        } else {
            digits.parse().ok()
        }
    }
}
