#![allow(dead_code)]
use velox_metadata::Numbering;

pub const TITLES: [&str; 20] = [
    "星海邮局",
    "长夜行",
    "九",
    "雾",
    "1987弄堂",
    "Signal 2049",
    "Winter of 1962",
    "月背来信：归途",
    "Dr. Okafor's 3rd Floor",
    "Tinker's Row",
    "Marlow & Finch",
    "鉄の庭",
    "ぼくらの放課後レシピ",
    "星降る駅",
    "潮風の約束",
    "2046号房客",
    "第七码头的猫",
    "The Harbor Accord",
    "Copper Vale",
    "1998年的夏天",
];

pub const TAILS: [&str; 10] = [
    "1080p",
    "2160p.WEB-DL",
    "720p",
    "4K",
    "HDR.1080p",
    "中字",
    "简中",
    "高码率",
    "国语中字",
    "x264.WEBRip",
];

pub fn xorshift64(state: &mut u64) -> u64 {
    let mut x = *state;
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    *state = x;
    x
}

pub fn cn_num(n: u32) -> &'static str {
    match n {
        1 => "一",
        2 => "二",
        3 => "三",
        4 => "四",
        5 => "五",
        6 => "六",
        7 => "七",
        8 => "八",
        9 => "九",
        _ => "十",
    }
}

pub struct Layout {
    folder: String,
    season: Option<u32>,
}

pub fn make_layout(idx: usize, title: &str, season: u32) -> Layout {
    match idx {
        0 => Layout {
            folder: format!("剧集/{title}/Season {season}"),
            season: Some(season),
        },
        1 => Layout {
            folder: format!("动画/{title}"),
            season: None,
        },
        2 => Layout {
            folder: format!("未知目录A/未知目录B/{title}/第{}季", cn_num(season)),
            season: Some(season),
        },
        3 => Layout {
            folder: format!("网盘/追剧/{title}"),
            season: None,
        },
        4 => Layout {
            folder: format!("综艺/{title} 2024"),
            season: None,
        },
        _ => Layout {
            folder: format!("剧集/{title}/S{season:02}"),
            season: Some(season),
        },
    }
}

#[derive(Debug, Default)]
pub struct ExpectedNumbering {
    pub season: Option<u32>,
    pub episodes: Vec<u32>,
    pub special: Option<(Option<u32>, Option<String>)>,
    pub part: Option<u32>,
    pub date: Option<(u16, u8, u8)>,
    pub issue: Option<u32>,
    pub final_season: bool,
    pub numberless: bool,
}

pub fn make_form(
    idx: usize,
    title: &str,
    layout_season: Option<u32>,
    e: u32,
    e2: u32,
    num: u32,
) -> (String, ExpectedNumbering) {
    let s = layout_season.unwrap_or((num % 3) + 1);
    let with_layout = |eps: Vec<u32>| ExpectedNumbering {
        season: layout_season,
        episodes: eps,
        ..Default::default()
    };
    let explicit = |eps: Vec<u32>| ExpectedNumbering {
        season: Some(s),
        episodes: eps,
        ..Default::default()
    };
    match idx {
        0 => (format!("{title} - S{s:02}E{e:02}"), explicit(vec![e])),
        1 => (
            format!("{title}.S{s:02}E{e:02}E{e2:02}"),
            explicit(vec![e, e2]),
        ),
        2 => (format!("{title}.{s}x{e:02}"), explicit(vec![e])),
        3 => (format!("{title} Season {s} Episode {e}"), explicit(vec![e])),
        4 => (format!("{title} Series {s} Episode {e}"), explicit(vec![e])),
        5 => (format!("{title} 第{s}季第{e}集"), explicit(vec![e])),
        6 => (format!("{title} 第{e}集"), with_layout(vec![e])),
        7 => (format!("{title} 第{}话", cn_num(e)), with_layout(vec![e])),
        8 => (format!("{title} EP{e:02}"), with_layout(vec![e])),
        9 => (format!("[SubA] {title} - E{e:02}"), with_layout(vec![e])),
        10 => (format!("{title} {e:02}"), with_layout(vec![e])),
        11 => (format!("{title} {e}"), with_layout(vec![e])),
        12 => (format!("{title}.{e:02}v2"), with_layout(vec![e])),
        13 => (format!("{title} - {e}"), with_layout(vec![e])),
        14 => (format!("{title}（{e}）"), with_layout(vec![e])),
        15 => (format!("{title}-{e}"), with_layout(vec![e])),
        16 => (format!("{title} 第{e:02}话"), with_layout(vec![e])),
        17 => (format!("{title}.E{e:02}E{e2:02}"), with_layout(vec![e, e2])),
        18 => (format!("{title} - {e}of12"), with_layout(vec![e])),
        19 => (
            format!("{title} OVA{num:02}"),
            ExpectedNumbering {
                special: Some((Some(num), None)),
                ..Default::default()
            },
        ),
        20 => (
            format!("{title} SP{num:02}"),
            ExpectedNumbering {
                special: Some((Some(num), None)),
                ..Default::default()
            },
        ),
        21 => (
            format!("{title} {e}.5"),
            ExpectedNumbering {
                special: Some((None, Some(format!("{e}.5")))),
                ..Default::default()
            },
        ),
        22 => (format!("{title} 第{e}期"), with_layout(vec![e])),
        23 => (
            format!("{title} EP{e:02} 上"),
            ExpectedNumbering {
                part: Some(1),
                ..with_layout(vec![e])
            },
        ),
        24 => (
            format!("{title} 第{}话「小标题」", cn_num(e)),
            with_layout(vec![e]),
        ),
        25 => (
            format!("{title} 第三部 - {e:02}"),
            ExpectedNumbering {
                season: Some(3),
                episodes: vec![e],
                ..Default::default()
            },
        ),
        26 => (
            format!("{title} 3rd Season - {e:02}"),
            ExpectedNumbering {
                season: Some(3),
                episodes: vec![e],
                ..Default::default()
            },
        ),
        27 => (
            format!("{title} S3 - {e:02}"),
            ExpectedNumbering {
                season: Some(3),
                episodes: vec![e],
                ..Default::default()
            },
        ),
        28 => (
            format!("{title} 第三季 - {e:02}"),
            ExpectedNumbering {
                season: Some(3),
                episodes: vec![e],
                ..Default::default()
            },
        ),
        29 => (
            format!("{title} 最终季 - {e:02}"),
            ExpectedNumbering {
                final_season: true,
                ..with_layout(vec![e])
            },
        ),
        30 => (format!("{title} 全8话合集"), with_layout((1..=8).collect())),
        31 => (
            format!("{title} 第二季 全6话合集"),
            ExpectedNumbering {
                season: Some(2),
                episodes: (1..=6).collect(),
                ..Default::default()
            },
        ),
        32 => (format!("{title} Part {e}"), with_layout(vec![e])),
        33 => (format!("{e:02} - 40 Days"), with_layout(vec![e])),
        _ => (
            format!("{title} 第{e}期 2024-06-{e:02}"),
            ExpectedNumbering {
                season: layout_season,
                date: Some((2024, 6, e as u8)),
                issue: Some(e),
                ..Default::default()
            },
        ),
    }
}

pub struct ComboExtra {
    pub file: String,
    pub title: String,
    pub expected: ExpectedNumbering,
    pub is_movie: bool,
}

pub struct ComboCase {
    pub folder: String,
    pub file: String,
    pub title: String,
    pub expected: ExpectedNumbering,
    pub extra_files: Vec<ComboExtra>,
    pub is_movie: bool,
    pub expected_res: Option<String>,
    pub expected_episode_title: Option<String>,
    pub expected_kind: Option<&'static str>,
    pub expected_year: Option<u16>,
}

const FOLDER_TITLE_FORMS: usize = 19;
const FOLDER_EPISODE_FORMS: usize = 22;
const FOLDER_PREFIX_FORMS: usize = 15;

fn folder_title_case(
    variant: usize,
    layout: &Layout,
    title: &str,
    e: u32,
    e2: u32,
    num: u32,
) -> ComboCase {
    let s = (num % 3) + 1;
    let layout_season = layout.season;
    let with_layout = |eps: Vec<u32>| ExpectedNumbering {
        season: layout_season,
        episodes: eps,
        ..Default::default()
    };
    let base = |folder: String,
                file: String,
                expected_title: String,
                expected: ExpectedNumbering| ComboCase {
        folder,
        file,
        title: expected_title,
        expected,
        extra_files: Vec::new(),
        is_movie: false,
        expected_res: None,
        expected_episode_title: None,
        expected_kind: None,
        expected_year: None,
    };
    match variant {
        0 => base(
            layout.folder.clone(),
            format!("{title}{e:02}.mkv"),
            title.to_owned(),
            with_layout(vec![e]),
        ),
        1 => base(
            layout.folder.clone(),
            format!("{title} [第{e:02}集].mkv"),
            title.to_owned(),
            with_layout(vec![e]),
        ),
        2 => base(
            layout.folder.clone(),
            format!("{title} [{e:02}END].mkv"),
            title.to_owned(),
            with_layout(vec![e]),
        ),
        3 => base(
            layout.folder.clone(),
            format!("{title} {e}화.mkv"),
            title.to_owned(),
            with_layout(vec![e]),
        ),
        4 => base(
            layout.folder.clone(),
            format!("{title} 제{e}화.mkv"),
            title.to_owned(),
            with_layout(vec![e]),
        ),
        5 => base(
            layout.folder.clone(),
            format!("{title} {e}회.mkv"),
            title.to_owned(),
            with_layout(vec![e]),
        ),
        6 => base(
            layout.folder.clone(),
            format!("{title} {e}-{e2}.mkv"),
            title.to_owned(),
            with_layout(vec![e, e2]),
        ),
        7 => base(
            layout.folder.clone(),
            format!("{title} #{e:02}.mkv"),
            title.to_owned(),
            with_layout(vec![e]),
        ),
        8 => base(
            format!("剧集/{title}"),
            format!("{title} 完整版.mkv"),
            title.to_owned(),
            ExpectedNumbering {
                numberless: true,
                ..Default::default()
            },
        ),
        9 => {
            let mut case = base(
                format!("剧集/{title} 01-24 1080P"),
                format!("{title} 第{e}集.mkv"),
                title.to_owned(),
                ExpectedNumbering {
                    season: None,
                    episodes: vec![e],
                    ..Default::default()
                },
            );
            case.expected_res = Some("1080p".into());
            case
        }
        10 => base(
            format!("综艺/{title} 2024"),
            format!("{title} 5月1日 上.mkv"),
            title.to_owned(),
            ExpectedNumbering {
                part: Some(1),
                date: Some((2024, 5, 1)),
                ..Default::default()
            },
        ),
        11 => base(
            format!("TV/{title} 2024"),
            format!("{title}.2024.S{s:02}E{e:02}.mkv"),
            title.to_owned(),
            ExpectedNumbering {
                season: Some(s),
                episodes: vec![e],
                ..Default::default()
            },
        ),
        12 => base(
            format!("剧集/{title} Season {s}"),
            format!("{title}{s}.E{e:02}.mp4"),
            title.to_owned(),
            ExpectedNumbering {
                season: Some(s),
                episodes: vec![e],
                ..Default::default()
            },
        ),
        13 => ComboCase {
            folder: format!("电影/{title} Collection"),
            file: format!("{title}.2010.春潮.mkv"),
            title: "春潮".into(),
            expected: ExpectedNumbering::default(),
            extra_files: vec![ComboExtra {
                file: format!("{title}.2013.秋雨.mkv"),
                title: "秋雨".into(),
                expected: ExpectedNumbering::default(),
                is_movie: true,
            }],
            is_movie: true,
            expected_res: None,
            expected_episode_title: None,
            expected_kind: None,
            expected_year: None,
        },
        14 => base(
            format!("剧集/{title}"),
            format!("{title}.3D.HSBS.2019.S{s:02}E{e:02}.mkv"),
            title.to_owned(),
            ExpectedNumbering {
                season: Some(s),
                episodes: vec![e],
                ..Default::default()
            },
        ),
        15 => base(
            layout.folder.clone(),
            format!("{title}.S{s:02}E{e:02} - 副本 (2).mkv"),
            title.to_owned(),
            ExpectedNumbering {
                season: Some(s),
                episodes: vec![e],
                ..Default::default()
            },
        ),
        16 => base(
            format!("动画/{title}/SPs"),
            format!("[Grp] {title} [SP{e:02}][1080p].mkv"),
            title.to_owned(),
            ExpectedNumbering {
                season: Some(0),
                episodes: vec![e],
                ..Default::default()
            },
        ),
        17 => base(
            layout.folder.clone(),
            format!("{title} 特别篇.mkv"),
            title.to_owned(),
            ExpectedNumbering {
                special: Some((None, Some("特别篇".into()))),
                ..Default::default()
            },
        ),
        18 => {
            let mut case = base(
                format!("剧集/{title}"),
                format!("{title}.S{s:02}E{e:02}.the.quiet.morning.mkv"),
                title.to_owned(),
                ExpectedNumbering {
                    season: Some(s),
                    episodes: vec![e],
                    ..Default::default()
                },
            );
            case.expected_episode_title = Some("The Quiet Morning".into());
            case
        }
        _ => base(
            layout.folder.clone(),
            format!("{title} - {e:02}.mkv"),
            title.to_owned(),
            with_layout(vec![e]),
        ),
    }
}

fn has_han_test(s: &str) -> bool {
    s.chars().any(|c| {
        matches!(
            c as u32,
            0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF
        )
    })
}

fn to_fullwidth_test(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                char::from_u32(c as u32 + 0xFEE0).unwrap_or(c)
            } else if c == ' ' {
                '\u{3000}'
            } else {
                c
            }
        })
        .collect()
}

fn folder_episode_case(
    variant: usize,
    layout: &Layout,
    title: &str,
    e: u32,
    e2: u32,
    num: u32,
    tail: &str,
) -> ComboCase {
    let s = (num % 3) + 1;
    let cn_title = if has_han_test(title) {
        title
    } else {
        "星海邮局"
    };
    let latin_title = if title.is_ascii()
        && title.chars().all(|c| c.is_ascii_alphabetic() || c == ' ')
        && !title.contains("  ")
    {
        title
    } else if num.is_multiple_of(2) {
        "Copper Vale"
    } else {
        "The Harbor Accord"
    };
    let dots = latin_title.replace(' ', ".");
    let base = |folder: String,
                file: String,
                expected_title: String,
                expected: ExpectedNumbering| ComboCase {
        folder,
        file,
        title: expected_title,
        expected,
        extra_files: Vec::new(),
        is_movie: false,
        expected_res: None,
        expected_episode_title: None,
        expected_kind: None,
        expected_year: None,
    };
    let with_season = |eps: Vec<u32>| ExpectedNumbering {
        season: Some(s),
        episodes: eps,
        ..Default::default()
    };
    let no_season = |eps: Vec<u32>| ExpectedNumbering {
        season: None,
        episodes: eps,
        ..Default::default()
    };
    match variant {
        0 => {
            let word = ["One", "Two", "Three"][(s - 1) as usize];
            base(
                format!("欧美/{title}/Season {word}"),
                format!("Season {s} Episode {e} - Harbor Light {tail}.mkv"),
                title.to_owned(),
                with_season(vec![e]),
            )
        }
        1 => base(
            format!("TV/{title}/Series {s}"),
            format!("{title} S{s:02}E{e:02} {tail}.mkv"),
            title.to_owned(),
            with_season(vec![e]),
        ),
        2 => base(
            format!("韩剧/{title}/시즌{s}"),
            format!("{title} S{s:02}E{e:02} {tail}.mkv"),
            title.to_owned(),
            with_season(vec![e]),
        ),
        3 => {
            let year = 2001 + (num as u16 % 3) * 4;
            ComboCase {
                folder: format!("BD/{title} ({year})/BDMV/STREAM"),
                file: format!("{:05}.m2ts", 100 + e),
                title: title.to_owned(),
                expected: ExpectedNumbering::default(),
                extra_files: Vec::new(),
                is_movie: false,
                expected_res: None,
                expected_episode_title: None,
                expected_kind: Some("disc"),
                expected_year: Some(year),
            }
        }
        4 => base(
            format!("Docs/{title}"),
            format!("{title} - S{s:02}E{e:02} - 2022-03-{e:02} - Harbor {tail}.mkv"),
            title.to_owned(),
            with_season(vec![e]),
        ),
        5 => base(
            layout.folder.clone(),
            format!("{title}.S{s:02}E{e:02}-E{e2:02} {tail}.mkv"),
            title.to_owned(),
            with_season(vec![e, e2]),
        ),
        6 => base(
            layout.folder.clone(),
            format!("{title} {s}x{e:02}-{e2:02} {tail}.mkv"),
            title.to_owned(),
            with_season(vec![e, e2]),
        ),
        7 => base(
            layout.folder.clone(),
            format!("{title} S{s} - {e:02}.5 [1080p] {tail}.mkv"),
            title.to_owned(),
            ExpectedNumbering {
                special: Some((None, Some(format!("{e:02}.5")))),
                ..Default::default()
            },
        ),
        8 => base(
            format!("动漫/{title}"),
            format!("{title}{s}期 {e:02} {tail}.mkv"),
            title.to_owned(),
            with_season(vec![e]),
        ),
        9 => base(
            format!("韩剧/{title} 시즌{s}"),
            format!("{title}{s}.E{e:02} {tail}.mkv"),
            title.to_owned(),
            with_season(vec![e]),
        ),
        10 => {
            let ep_extra = if e == 8 { 9 } else { e + 1 };
            let mut case = base(
                format!("电视剧/{title}"),
                format!("{title}{e:02} {tail} 韩语中字.mkv"),
                title.to_owned(),
                no_season(vec![e]),
            );
            case.extra_files.push(ComboExtra {
                file: format!("{title}{ep_extra:02} {tail} 韩语中字.mkv"),
                title: title.to_owned(),
                expected: no_season(vec![ep_extra]),
                is_movie: false,
            });
            case
        }
        11 => ComboCase {
            folder: format!("电影/{cn_title}"),
            file: format!("{cn_title}1994修复版 {tail}.mkv"),
            title: cn_title.to_owned(),
            expected: ExpectedNumbering::default(),
            extra_files: Vec::new(),
            is_movie: true,
            expected_res: None,
            expected_episode_title: None,
            expected_kind: None,
            expected_year: Some(1994),
        },
        12 => ComboCase {
            folder: format!("电影/{cn_title}"),
            file: format!("{cn_title}.2018.国语版 {tail}.mkv"),
            title: cn_title.to_owned(),
            expected: ExpectedNumbering::default(),
            extra_files: Vec::new(),
            is_movie: true,
            expected_res: None,
            expected_episode_title: None,
            expected_kind: None,
            expected_year: Some(2018),
        },
        13 => {
            let ep = 1 + (e % 3);
            let ep_extra = ep + 1;
            let mut case = base(
                format!("Series/{latin_title}"),
                format!("{dots}.{s}{ep:02}.hdtv {tail}.mkv"),
                latin_title.to_owned(),
                with_season(vec![ep]),
            );
            case.extra_files.push(ComboExtra {
                file: format!("{dots}.{s}{ep_extra:02}.hdtv {tail}.mkv"),
                title: latin_title.to_owned(),
                expected: with_season(vec![ep_extra]),
                is_movie: false,
            });
            case
        }
        14 => ComboCase {
            folder: format!("美剧/{latin_title} 1994"),
            file: format!("{dots}.1994.S{s:02}E{e:02}.Pilot {tail}.mkv"),
            title: format!("{latin_title} 1994"),
            expected: with_season(vec![e]),
            extra_files: Vec::new(),
            is_movie: false,
            expected_res: None,
            expected_episode_title: None,
            expected_kind: None,
            expected_year: Some(1994),
        },
        15 => base(
            format!("网盘/{cn_title}"),
            format!("【{cn_title}】Preview Episode {tail}.mkv"),
            cn_title.to_owned(),
            ExpectedNumbering {
                numberless: true,
                ..Default::default()
            },
        ),
        16 => ComboCase {
            folder: format!("电影/导演合集/{cn_title}"),
            file: format!("{cn_title}.-.新篇.2003 {tail}.mkv"),
            title: "新篇".to_owned(),
            expected: ExpectedNumbering::default(),
            extra_files: Vec::new(),
            is_movie: true,
            expected_res: None,
            expected_episode_title: None,
            expected_kind: None,
            expected_year: Some(2003),
        },
        17 => {
            let word = [
                "Trailer Park",
                "The Meeting Room",
                "76 Trombones Short",
                "Sample Lesson",
                "The Scene",
            ][(num as usize) % 5];
            base(
                format!("剧/{title}/Season {s}"),
                format!("{title}.S{s:02}E{e:02} - {word} {tail}.mkv"),
                title.to_owned(),
                with_season(vec![e]),
            )
        }
        18 => base(
            format!("综艺/{title}"),
            format!("{title}.EP{e:02}.2407{e:02}.嘉宾 {tail}.mp4"),
            title.to_owned(),
            ExpectedNumbering {
                date: Some((2024, 7, e as u8)),
                issue: Some(e),
                ..Default::default()
            },
        ),
        19 => ComboCase {
            folder: "电影/按年份/2008".to_owned(),
            file: format!("{cn_title} {tail}.mkv"),
            title: cn_title.to_owned(),
            expected: ExpectedNumbering::default(),
            extra_files: Vec::new(),
            is_movie: true,
            expected_res: None,
            expected_episode_title: None,
            expected_kind: None,
            expected_year: Some(2008),
        },
        20 => ComboCase {
            folder: "电影/2024".to_owned(),
            file: format!("{cn_title} {tail}.mkv"),
            title: cn_title.to_owned(),
            expected: ExpectedNumbering::default(),
            extra_files: Vec::new(),
            is_movie: true,
            expected_res: None,
            expected_episode_title: None,
            expected_kind: None,
            expected_year: Some(2024),
        },
        _ => ComboCase {
            folder: "电影".to_owned(),
            file: format!(
                "{}　国语版 {tail}.mkv",
                to_fullwidth_test(&latin_title.to_ascii_lowercase())
            ),
            title: latin_title.to_owned(),
            expected: ExpectedNumbering::default(),
            extra_files: Vec::new(),
            is_movie: true,
            expected_res: None,
            expected_episode_title: None,
            expected_kind: None,
            expected_year: None,
        },
    }
}

fn folder_prefix_case(
    variant: usize,
    title: &str,
    e: u32,
    e2: u32,
    num: u32,
    cn_title: &str,
    latin_title: &str,
) -> ComboCase {
    let s = (num % 3) + 1;
    let base = |folder: String,
                file: String,
                expected_title: String,
                expected: ExpectedNumbering| ComboCase {
        folder,
        file,
        title: expected_title,
        expected,
        extra_files: Vec::new(),
        is_movie: false,
        expected_res: None,
        expected_episode_title: None,
        expected_kind: None,
        expected_year: None,
    };
    let with_season = |eps: Vec<u32>| ExpectedNumbering {
        season: Some(s),
        episodes: eps,
        ..Default::default()
    };
    match variant {
        0 => base(
            format!("TV/{title}"),
            format!("{title}.S{s:02}E{e:02}.mkv"),
            title.to_owned(),
            with_season(vec![e]),
        ),
        1 => ComboCase {
            folder: format!("电影/{cn_title}"),
            file: "DISC1.avi".into(),
            title: cn_title.to_owned(),
            expected: ExpectedNumbering::default(),
            extra_files: Vec::new(),
            is_movie: true,
            expected_res: None,
            expected_episode_title: None,
            expected_kind: None,
            expected_year: None,
        },
        2 => {
            let mut case = base(
                format!("剧/{title}"),
                format!("{title} 1-01.mkv"),
                title.to_owned(),
                ExpectedNumbering {
                    season: Some(1),
                    episodes: vec![1],
                    ..Default::default()
                },
            );
            case.extra_files.push(ComboExtra {
                file: format!("{title} 2-01.mkv"),
                title: title.to_owned(),
                expected: ExpectedNumbering {
                    season: Some(2),
                    episodes: vec![1],
                    ..Default::default()
                },
                is_movie: false,
            });
            case
        }
        3 => base(
            format!("电视剧/{title}"),
            format!("{title}.EP01-EP02.合并版.mp4"),
            title.to_owned(),
            ExpectedNumbering {
                episodes: vec![1, 2],
                ..Default::default()
            },
        ),
        4 => base(
            format!("动漫/{title}/OVA"),
            "01.mp4".into(),
            title.to_owned(),
            ExpectedNumbering {
                special: Some((Some(1), Some("OVA".into()))),
                ..Default::default()
            },
        ),
        5 => base(
            format!("综艺/{title}"),
            format!("240601 {title} EP01.mp4"),
            title.to_owned(),
            ExpectedNumbering {
                date: Some((2024, 6, 1)),
                issue: Some(1),
                ..Default::default()
            },
        ),
        6 => ComboCase {
            folder: format!("动画/{title}/特典映像"),
            file: "01.mp4".into(),
            title: title.to_owned(),
            expected: ExpectedNumbering::default(),
            extra_files: Vec::new(),
            is_movie: false,
            expected_res: None,
            expected_episode_title: None,
            expected_kind: Some("extra"),
            expected_year: None,
        },
        7 => ComboCase {
            folder: format!("电影/{cn_title}"),
            file: format!("{cn_title}.终极剪辑版.2019.mkv"),
            title: cn_title.to_owned(),
            expected: ExpectedNumbering::default(),
            extra_files: Vec::new(),
            is_movie: true,
            expected_res: None,
            expected_episode_title: None,
            expected_kind: None,
            expected_year: Some(2019),
        },
        8 => ComboCase {
            folder: format!("原盘/{title} 2009/DISC1/BDMV/STREAM"),
            file: "00000.m2ts".into(),
            title: title.to_owned(),
            expected: ExpectedNumbering::default(),
            extra_files: Vec::new(),
            is_movie: false,
            expected_res: None,
            expected_episode_title: None,
            expected_kind: Some("disc"),
            expected_year: Some(2009),
        },
        9 => base(
            format!("剧/{title}"),
            format!("✅{e:02} {title}.mp4"),
            title.to_owned(),
            ExpectedNumbering {
                episodes: vec![e],
                ..Default::default()
            },
        ),
        10 => ComboCase {
            folder: "硬盘/Films/1998".into(),
            file: format!("{title}.avi"),
            title: title.to_owned(),
            expected: ExpectedNumbering::default(),
            extra_files: Vec::new(),
            is_movie: true,
            expected_res: None,
            expected_episode_title: None,
            expected_kind: None,
            expected_year: Some(1998),
        },
        11 => base(
            format!("动漫/{title}"),
            format!("{title} II [{e:02}][1080p].mp4"),
            title.to_owned(),
            ExpectedNumbering {
                season: Some(2),
                episodes: vec![e],
                ..Default::default()
            },
        ),
        12 => ComboCase {
            folder: format!("TV/{title} (2005)/S01"),
            file: "03 - 1999.avi".into(),
            title: title.to_owned(),
            expected: ExpectedNumbering {
                season: Some(1),
                episodes: vec![3],
                ..Default::default()
            },
            extra_files: Vec::new(),
            is_movie: false,
            expected_res: None,
            expected_episode_title: Some("1999".into()),
            expected_kind: None,
            expected_year: Some(2005),
        },
        13 => ComboCase {
            folder: format!("TV/{latin_title}"),
            file: format!("{latin_title}.1994.S{s:02}E{e:02}.mkv"),
            title: latin_title.to_owned(),
            expected: with_season(vec![e]),
            extra_files: Vec::new(),
            is_movie: false,
            expected_res: None,
            expected_episode_title: None,
            expected_kind: None,
            expected_year: Some(1994),
        },
        _ => base(
            format!("综艺/{title}"),
            format!("20240615 {title} EP{e2:02}.mp4"),
            title.to_owned(),
            ExpectedNumbering {
                date: Some((2024, 6, 15)),
                issue: Some(e2),
                ..Default::default()
            },
        ),
    }
}

pub fn generate_combo_cases(total: usize) -> Vec<ComboCase> {
    let mut state: u64 = 0x9e3779b97f4a7c15;
    let mut out = Vec::with_capacity(total);
    for _ in 0..total {
        let layout_idx = (xorshift64(&mut state) % 6) as usize;
        let title = TITLES[(xorshift64(&mut state) % 20) as usize];
        let form_idx = (xorshift64(&mut state)
            % (35 + FOLDER_TITLE_FORMS + FOLDER_EPISODE_FORMS + FOLDER_PREFIX_FORMS) as u64)
            as usize;
        let tail = TAILS[(xorshift64(&mut state) % 10) as usize];
        let season = ((xorshift64(&mut state) % 3) + 1) as u32;
        let e = ((xorshift64(&mut state) % 8) + 1) as u32;
        let e2 = e + 1;
        let num = ((xorshift64(&mut state) % 3) + 1) as u32;
        let layout = make_layout(layout_idx, title, season);
        let cn_title = if has_han_test(title) {
            title
        } else {
            "星海邮局"
        };
        let latin_title = if title.is_ascii()
            && title.chars().all(|c| c.is_ascii_alphabetic() || c == ' ')
            && !title.contains("  ")
        {
            title
        } else if num.is_multiple_of(2) {
            "Copper Vale"
        } else {
            "The Harbor Accord"
        };
        if form_idx >= 35 + FOLDER_TITLE_FORMS + FOLDER_EPISODE_FORMS {
            out.push(folder_prefix_case(
                form_idx - (35 + FOLDER_TITLE_FORMS + FOLDER_EPISODE_FORMS),
                title,
                e,
                e2,
                num,
                cn_title,
                latin_title,
            ));
            continue;
        }
        if form_idx >= 35 + FOLDER_TITLE_FORMS {
            out.push(folder_episode_case(
                form_idx - (35 + FOLDER_TITLE_FORMS),
                &layout,
                title,
                e,
                e2,
                num,
                tail,
            ));
            continue;
        }
        if form_idx >= 35 {
            out.push(folder_title_case(form_idx - 35, &layout, title, e, e2, num));
            continue;
        }
        let (core, expected) = make_form(form_idx, title, layout.season, e, e2, num);
        let file = format!("{core} {tail}.mkv");
        out.push(ComboCase {
            folder: layout.folder,
            file,
            title: title.to_owned(),
            expected,
            extra_files: Vec::new(),
            is_movie: false,
            expected_res: None,
            expected_episode_title: None,
            expected_kind: None,
            expected_year: None,
        });
    }
    out
}

pub fn numbering_ok(
    actual: &Numbering,
    expected: &ExpectedNumbering,
    part: Option<u32>,
    final_season: bool,
) -> bool {
    if expected.part.is_some() && part != expected.part {
        return false;
    }
    if expected.final_season != final_season {
        return false;
    }
    if expected.numberless {
        return match actual {
            Numbering::None => true,
            Numbering::Season { episodes, .. } | Numbering::Running { episodes } => {
                episodes.is_empty()
            }
            _ => false,
        };
    }
    if let Some((number, label)) = &expected.special {
        return match actual {
            Numbering::Special {
                number: actual_number,
                label: actual_label,
            } => {
                let number_ok = actual_number == number;
                let label_ok = label
                    .as_ref()
                    .is_none_or(|l| actual_label.eq_ignore_ascii_case(l));
                number_ok && label_ok
            }
            _ => false,
        };
    }
    if let Some((year, month, day)) = expected.date {
        return match actual {
            Numbering::Date {
                season,
                year: ay,
                month: am,
                day: ad,
                issue,
                ..
            } => {
                *season == expected.season
                    && *ay == year
                    && *am == month
                    && *ad == day
                    && (expected.issue.is_none() || *issue == expected.issue)
            }
            _ => false,
        };
    }
    match actual {
        Numbering::Season {
            season, episodes, ..
        } => Some(*season) == expected.season && *episodes == expected.episodes,
        Numbering::Running { episodes } => {
            expected.season.is_none() && *episodes == expected.episodes
        }
        _ => false,
    }
}
