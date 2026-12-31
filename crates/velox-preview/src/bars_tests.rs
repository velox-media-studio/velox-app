use super::*;

const W: u32 = 640;
const H: u32 = 360;

/// A BGRA picture of one grey level per pixel.
struct Picture(Vec<u8>, u32, u32);

impl Picture {
    fn filled(width: u32, height: u32, level: u8) -> Self {
        let mut data = vec![level; (width * height * 4) as usize];
        data.iter_mut().skip(3).step_by(4).for_each(|a| *a = 255);
        Self(data, width, height)
    }

    fn black() -> Self {
        Self::filled(W, H, 0)
    }

    fn rect(mut self, x: u32, y: u32, width: u32, height: u32, level: u8) -> Self {
        for row in y..y + height {
            for column in x..x + width {
                let at = ((row * self.1 + column) * 4) as usize;
                self.0[at..at + 3].fill(level);
            }
        }
        self
    }

    /// Content inside the given bars.
    fn barred(top: u32, bottom: u32, left: u32, right: u32) -> Self {
        Self::black().rect(left, top, W - left - right, H - top - bottom, 120)
    }
}

const LENGTH: u64 = 1_000_000;

/// The time of the nth picture, well inside a video `LENGTH` long.
fn at(n: usize) -> u64 {
    100_000 + n as u64 * 1_000
}

fn find(pictures: &[Picture]) -> Bars {
    let mut finder = BarFinder::new(LENGTH);
    for (n, picture) in pictures.iter().enumerate() {
        finder.add(at(n), picture.1, picture.2, &picture.0);
    }
    finder.finish()
}

fn eight(make: impl Fn() -> Picture) -> Vec<Picture> {
    (0..8).map(|_| make()).collect()
}

/// What cutting a bar of this many pixels publishes.
fn cut(pixels: u32, length: u32) -> f64 {
    f64::from(pixels + 1) / f64::from(length)
}

#[test]
fn bars_above_and_below() {
    let bars = find(&eight(|| Picture::barred(46, 46, 0, 0)));
    let expected = Bars {
        top: cut(46, H),
        bottom: cut(46, H),
        ..Bars::default()
    };
    assert_eq!(bars, expected);
}

#[test]
fn bars_left_and_right() {
    let bars = find(&eight(|| Picture::barred(0, 0, 80, 80)));
    let expected = Bars {
        left: cut(80, W),
        right: cut(80, W),
        ..Bars::default()
    };
    assert_eq!(bars, expected);
}

#[test]
fn bars_on_all_four_sides() {
    let bars = find(&eight(|| Picture::barred(30, 30, 60, 60)));
    let expected = Bars {
        top: cut(30, H),
        bottom: cut(30, H),
        left: cut(60, W),
        right: cut(60, W),
    };
    assert_eq!(bars, expected);
}

#[test]
fn a_full_picture_has_none() {
    assert!(find(&eight(|| Picture::filled(W, H, 90))).is_none());
}

#[test]
fn a_bar_thinner_than_a_hundred_and_fiftieth_stays() {
    // 5 of 360 rows is under 1.5%, 6 is over.
    assert!(find(&eight(|| Picture::barred(5, 5, 0, 0))).is_none());
    assert_eq!(find(&eight(|| Picture::barred(6, 0, 0, 0))).top, cut(6, H));
}

#[test]
fn black_and_very_dark_openings_do_not_count() {
    let mut pictures = vec![
        Picture::black(),
        Picture::filled(W, H, 20),
        // A small logo on black: far under a fifth of the picture.
        Picture::black().rect(270, 150, 100, 60, 200),
    ];
    let mut finder = BarFinder::new(LENGTH);
    for (n, picture) in pictures.iter().enumerate() {
        finder.add(at(n), W, H, &picture.0);
    }
    assert_eq!(finder.counted(), 0);
    assert!(finder.finish().is_none());

    pictures.extend((0..5).map(|_| Picture::barred(46, 46, 0, 0)));
    assert_eq!(find(&pictures).top, cut(46, H));
}

#[test]
fn a_subtitle_in_the_lower_bar_keeps_it() {
    // Most pictures have nothing below; a few carry a line of text there.
    let mut pictures: Vec<_> = (0..5).map(|_| Picture::barred(46, 46, 0, 0)).collect();
    pictures.extend((0..3).map(|_| Picture::barred(46, 46, 0, 0).rect(200, 330, 240, 14, 230)));
    let bars = find(&pictures);
    assert_eq!(bars.top, cut(46, H));
    // Cut only up to the text, not through it.
    assert_eq!(bars.bottom, 0.0);

    // One line alone is not enough to agree on, so nothing below is cut.
    let mut pictures = eight(|| Picture::barred(46, 46, 0, 0));
    pictures.push(Picture::barred(46, 46, 0, 0).rect(200, 330, 240, 14, 230));
    assert_eq!(find(&pictures).bottom, 0.0);
}

#[test]
fn a_shape_that_changes_keeps_the_widest() {
    let mut pictures: Vec<_> = (0..4).map(|_| Picture::barred(46, 46, 0, 0)).collect();
    pictures.extend((0..4).map(|_| Picture::filled(W, H, 100)));
    assert!(find(&pictures).is_none());
}

#[test]
fn a_few_specks_of_noise_are_not_content() {
    // Up to 0.5% of a row is noise: 3 of 640.
    let bars = find(&eight(|| {
        Picture::barred(46, 46, 0, 0)
            .rect(10, 3, 1, 1, 255)
            .rect(300, 3, 1, 1, 255)
            .rect(600, 3, 1, 1, 255)
    }));
    assert_eq!(bars.top, cut(46, H));
}

#[test]
fn bars_that_are_not_quite_black_are_still_bars() {
    let bars = find(&eight(|| {
        Picture::filled(W, H, DARK as u8).rect(0, 46, W, H - 92, 120)
    }));
    assert_eq!(bars.top, cut(46, H));
    assert_eq!(bars.bottom, cut(46, H));
}

#[test]
fn each_side_has_its_own_width() {
    let bars = find(&eight(|| Picture::barred(20, 50, 10, 90)));
    let expected = Bars {
        top: cut(20, H),
        bottom: cut(50, H),
        left: cut(10, W),
        right: cut(90, W),
    };
    assert_eq!(bars, expected);
}

#[test]
fn a_side_needs_three_pictures_and_two_in_five() {
    let two = [Picture::barred(46, 46, 0, 0), Picture::barred(46, 46, 0, 0)];
    assert!(find(&two).is_none());
    // Three of eight at the outermost edge is under two in five; four of
    // eight is over.
    let mixed = |near: usize| {
        (0..8)
            .map(|i| Picture::barred(if i < near { 46 } else { 70 }, 0, 0, 0))
            .collect::<Vec<_>>()
    };
    assert_eq!(find(&mixed(3)).top, 0.0);
    assert_eq!(find(&mixed(4)).top, cut(46, H));
}

#[test]
fn a_published_result_only_shrinks() {
    let mut finder = BarFinder::new(LENGTH);
    for n in 0..5 {
        let picture = Picture::barred(60, 60, 0, 0);
        assert!(!finder.add(at(n), W, H, &picture.0));
    }
    assert_eq!(finder.result(), None);
    assert_eq!(finder.finish().top, cut(60, H));

    let deeper = Picture::barred(90, 90, 0, 0);
    assert!(!finder.add(200_000, W, H, &deeper.0));
    assert!(!finder.add(300_000, W, H, &deeper.0));
    let shallower = Picture::barred(40, 60, 0, 0);
    assert!(!finder.add(400_000, W, H, &shallower.0));
    assert!(finder.add(500_000, W, H, &shallower.0));
    assert_eq!(finder.result().unwrap().top, cut(40, H));
    assert_eq!(finder.result().unwrap().bottom, cut(60, H));
}

#[test]
fn a_bar_shrinks_only_for_two_pictures_far_apart() {
    let mut finder = BarFinder::new(LENGTH);
    for n in 0..8 {
        finder.add(at(n), W, H, &Picture::barred(60, 60, 0, 0).0);
    }
    finder.finish();
    let full = Picture::filled(W, H, 100);
    // One picture, and another too close to it.
    assert!(!finder.add(400_000, W, H, &full.0));
    assert!(!finder.add(429_999, W, H, &full.0));
    assert_eq!(finder.result().unwrap().top, cut(60, H));
    // Far enough from the first, but less deep: as far as both go.
    assert!(finder.add(430_000, W, H, &Picture::barred(30, 30, 0, 0).0));
    assert_eq!(finder.result().unwrap().top, cut(30, H));
    // Now two full pictures are far apart.
    assert!(finder.add(500_000, W, H, &full.0));
    assert!(finder.result().unwrap().is_none());
}

#[test]
fn pictures_at_the_ends_say_nothing() {
    let barred = Picture::barred(46, 46, 0, 0);
    let full = Picture::filled(W, H, 100);
    let mut finder = BarFinder::new(LENGTH);
    // A full opening seen before the survey is done, and credits after it.
    finder.add(0, W, H, &full.0);
    finder.add(29_999, W, H, &full.0);
    finder.add(970_001, W, H, &full.0);
    for n in 0..8 {
        finder.add(at(n), W, H, &barred.0);
    }
    assert_eq!(finder.counted(), 8);
    assert_eq!(finder.finish().top, cut(46, H));
    assert!(!finder.add(20_000, W, H, &full.0));
    assert!(!finder.add(990_000, W, H, &full.0));
    assert_eq!(finder.result().unwrap().top, cut(46, H));

    // Inside them, one full picture of the eight is enough to cut nothing.
    let mut pictures = eight(|| Picture::barred(46, 46, 0, 0));
    pictures[0] = Picture::filled(W, H, 100);
    assert!(find(&pictures).is_none());
}

#[test]
fn a_remembered_result_shrinks_and_never_grows() {
    let remembered = Bars {
        top: 0.1,
        bottom: 0.1,
        ..Bars::default()
    };
    let mut finder = BarFinder::seeded(remembered, LENGTH);
    assert_eq!(finder.result(), Some(remembered));
    assert!(!finder.add(100_000, W, H, &Picture::barred(90, 90, 0, 0).0));
    assert!(!finder.add(10_000, W, H, &Picture::filled(W, H, 100).0));
    assert!(!finder.add(200_000, W, H, &Picture::filled(W, H, 100).0));
    assert!(finder.add(300_000, W, H, &Picture::filled(W, H, 100).0));
    assert!(finder.finish().is_none());
}

#[test]
fn a_time_seen_before_is_not_counted_twice() {
    let mut finder = BarFinder::new(LENGTH);
    let picture = Picture::barred(46, 46, 0, 0);
    for _ in 0..8 {
        finder.add(400_000, W, H, &picture.0);
    }
    assert_eq!(finder.counted(), 1);
    // A picture of another size is left out too.
    finder.add(500_000, 320, 180, &Picture::filled(320, 180, 100).0);
    assert_eq!(finder.counted(), 1);
}

#[test]
fn a_side_speaks_for_the_opposite_one_when_they_are_alike() {
    // Below, only one dark picture reaches the edge the top is agreed on.
    let dark = |nearest: u32| {
        let mut pictures: Vec<_> = (0..7).map(|_| Picture::barred(46, 80, 0, 0)).collect();
        pictures.push(Picture::barred(46, nearest, 0, 0));
        find(&pictures)
    };
    assert_eq!(dark(48).top, cut(46, H));
    assert_eq!(dark(48).bottom, cut(48, H));
    assert_eq!(dark(49).bottom, 0.0);
    // The same from left to right.
    let mut pictures: Vec<_> = (0..7).map(|_| Picture::barred(0, 0, 100, 80)).collect();
    pictures.push(Picture::barred(0, 0, 80, 80));
    assert_eq!(find(&pictures).left, cut(80, W));
}

#[test]
fn a_dark_video_whose_bar_is_not_agreed_on_is_looked_at_further() {
    let mut survey = BarSurvey::new(1_000_000);
    let mut places = 0;
    // Each picture's content starts somewhere else, never at the edge.
    while let Some(time) = survey.next_request(&[]) {
        survey.add(time, W, H, &Picture::barred(46 + places * 4, 0, 0, 0).0);
        survey.looked(time);
        places += 1;
    }
    assert_eq!(places as usize, SURVEY_MAX);

    // Agreed on after all: no more than the first eight.
    let mut survey = BarSurvey::new(1_000_000);
    let mut places = 0;
    while let Some(time) = survey.next_request(&[]) {
        survey.add(time, W, H, &Picture::barred(46, 46, 0, 0).0);
        survey.looked(time);
        places += 1;
    }
    assert_eq!(places, 8);
}

/// The rules written out the slow way, to compare with.
fn naive(pictures: &[Picture]) -> Bars {
    let mut boxes: Vec<[u32; 4]> = Vec::new();
    for Picture(data, w, h) in pictures {
        let bright = |x: u32, y: u32| {
            let at = ((y * w + x) * 4) as usize;
            let (b, g, r) = (
                u32::from(data[at]),
                u32::from(data[at + 1]),
                u32::from(data[at + 2]),
            );
            (18 * b + 183 * g + 55 * r) / 256 > 24
        };
        let rows: Vec<u32> = (0..*h)
            .filter(|&y| {
                f64::from((0..*w).filter(|&x| bright(x, y)).count() as u32) > 0.005 * f64::from(*w)
            })
            .collect();
        let columns: Vec<u32> = (0..*w)
            .filter(|&x| {
                f64::from((0..*h).filter(|&y| bright(x, y)).count() as u32) > 0.005 * f64::from(*h)
            })
            .collect();
        if rows.is_empty() || columns.is_empty() {
            continue;
        }
        let (top, last_row) = (rows[0], rows[rows.len() - 1]);
        let (left, last_column) = (columns[0], columns[columns.len() - 1]);
        let area = (last_row - top + 1) * (last_column - left + 1);
        if f64::from(area) < 0.2 * f64::from(w * h) {
            continue;
        }
        boxes.push([top, h - 1 - last_row, left, w - 1 - last_column]);
    }
    let mut out = [0.0; 4];
    let Some(first) = pictures.first() else {
        return Bars::default();
    };
    let lengths = [first.2, first.2, first.1, first.1];
    if boxes.is_empty() {
        return Bars::default();
    }
    let least = |side: usize| boxes.iter().map(|b| b[side]).min().unwrap_or(0);
    let agreed = |side: usize| {
        let agreeing = boxes
            .iter()
            .filter(|b| b[side].abs_diff(least(side)) <= 1)
            .count();
        agreeing >= 3 && agreeing as f64 >= 0.4 * boxes.len() as f64
    };
    for (side, other) in [(0, 1), (1, 0), (2, 3), (3, 2)] {
        let least_here = least(side);
        let alike = least_here.abs_diff(least(other)) <= 2;
        if (agreed(side) || (alike && agreed(other)))
            && f64::from(least_here) >= 0.015 * f64::from(lengths[side])
        {
            out[side] = f64::from(least_here + 1) / f64::from(lengths[side]);
        }
    }
    Bars {
        top: out[0],
        bottom: out[1],
        left: out[2],
        right: out[3],
    }
}

#[test]
fn random_pictures_agree_with_the_slow_way() {
    let mut state = 0x2545_f491_4f6c_dd1d_u64;
    let mut below = move |limit: u32| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state % u64::from(limit.max(1))) as u32
    };
    let (w, h) = (96, 64);
    let mut cut_something = 0;
    for _ in 0..60 {
        // A set of pictures mostly sharing one shape, so sides often agree.
        let shape = [below(14), below(14), below(20), below(20)];
        let pictures: Vec<Picture> = (0..3 + below(10))
            .map(|_| {
                let mut edge = |i: usize| match below(8) {
                    0 => below(20),
                    1 => shape[i] + 1,
                    2 => 0,
                    _ => shape[i],
                };
                let [top, bottom, left, right] = [edge(0), edge(1), edge(2), edge(3)];
                let background = below(30) as u8;
                let mut picture = Picture::filled(w, h, background);
                if below(8) != 0 {
                    picture = picture.rect(left, top, w - left - right, h - top - bottom, 140);
                }
                for _ in 0..below(4) {
                    let (x, y) = (below(w - 3), below(h));
                    let width = 1 + below(3);
                    picture = picture.rect(x, y, width, 1, 200);
                }
                picture
            })
            .collect();
        let found = find(&pictures);
        assert_eq!(found, naive(&pictures));
        cut_something += usize::from(!found.is_none());
    }
    assert!(cut_something > 10, "{cut_something} sets had bars");
}

#[test]
fn a_survey_looks_at_eight_places_and_stops() {
    let mut survey = BarSurvey::new(100_000);
    let mut places = Vec::new();
    let picture = Picture::barred(46, 46, 0, 0);
    while let Some(at) = survey.next_request(&[]) {
        places.push(at / 1_000);
        survey.add(at, W, H, &picture.0);
        survey.looked(at);
    }
    assert_eq!(places, [8, 20, 32, 44, 56, 68, 80, 90]);
    let report = survey.news().unwrap();
    assert_eq!(report.bars.top, cut(46, H));
    assert!(report.keep);
    assert_eq!(survey.news(), None);
}

#[test]
fn a_survey_with_little_to_go_on_looks_further() {
    let mut survey = BarSurvey::new(100_000);
    let mut places = 0;
    while let Some(at) = survey.next_request(&[]) {
        places += 1;
        survey.add(at, W, H, &Picture::black().0);
        survey.looked(at);
    }
    assert_eq!(places, SURVEY_MAX);
    let report = survey.news().unwrap();
    assert!(report.bars.is_none() && !report.keep);
}

#[test]
fn a_survey_asks_for_each_keyframe_once() {
    let mut survey = BarSurvey::new(100_000);
    let mut places = Vec::new();
    while let Some(at) = survey.next_request(&[0, 30_000, 60_000]) {
        places.push(at);
        survey.looked(at);
    }
    places.sort_unstable();
    assert_eq!(places, [0, 30_000, 60_000]);
    assert!(survey.is_over());
}

#[test]
fn a_remembered_survey_asks_for_nothing() {
    let bars = Bars {
        top: 0.1,
        ..Bars::default()
    };
    let mut survey = BarSurvey::remembered(bars, 100_000);
    assert_eq!(survey.next_request(&[]), None);
    assert_eq!(survey.news(), None);
    survey.add(20_000, W, H, &Picture::filled(W, H, 100).0);
    assert_eq!(survey.news(), None);
    survey.add(60_000, W, H, &Picture::filled(W, H, 100).0);
    assert!(survey.news().unwrap().bars.is_none());
}

#[test]
fn the_crop_is_even_and_inside_the_bars() {
    let bars = Bars {
        top: 47.0 / 360.0,
        bottom: 47.0 / 360.0,
        ..Bars::default()
    };
    let rect = bars.crop(1920, 1080, 0).unwrap();
    assert_eq!(rect.to_string(), "1920x796+0+142");
    assert_eq!(Bars::default().crop(1920, 1080, 0), None);
}

#[test]
fn the_crop_of_a_turned_file_is_in_source_pixels() {
    // Seen upright: 10% off the top, 20% off the right.
    let bars = Bars {
        top: 0.1,
        right: 0.2,
        ..Bars::default()
    };
    let rect = |rotation| bars.crop(1000, 500, rotation).unwrap().to_string();
    assert_eq!(rect(0), "800x450+0+50");
    // Turned a quarter clockwise to stand upright: the source's left is the top.
    assert_eq!(rect(90), "900x400+100+100");
    assert_eq!(rect(180), "800x450+200+0");
    assert_eq!(rect(270), "900x400+0+0");
}
