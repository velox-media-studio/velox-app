//! Finding the black bars a video carries in its picture.
//!
//! Pure: it is given pictures and says what to cut. No threads, no files,
//! no player.
//!
//! Each picture is reduced to the box its content occupies. A side is cut
//! only where enough pictures agree on the same outermost edge, so a line of
//! subtitle in a bar keeps the bar, and a video whose shape changes along
//! the way keeps its widest shape. Once published, a result only ever gets
//! smaller.

use crate::planner::request_near;
use std::collections::BTreeSet;

/// A pixel brighter than this, out of 255, is not part of a black bar.
pub const DARK: u32 = 24;
/// Positions in a video, in percent, to look at: the first eight always, the
/// rest only while too few pictures count.
const SURVEY_PERCENT: [u64; 24] = [
    8, 20, 32, 44, 56, 68, 80, 90, 14, 26, 38, 50, 62, 74, 85, 95, 11, 23, 35, 47, 59, 71, 83, 5,
];
const SURVEY_FIRST: usize = 8;
#[cfg(test)]
const SURVEY_MAX: usize = SURVEY_PERCENT.len();
/// Pictures that must count for the survey to stop after the first eight, and
/// for a result to be worth keeping.
pub const SURVEY_ENOUGH: usize = 5;
/// Pictures that must put a side's outermost edge at the same place.
const AGREEING: usize = 3;

/// Black bars as parts of the picture, each 0 to 1 of the height (top,
/// bottom) or the width (left, right) of the upright picture.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Bars {
    pub top: f64,
    pub bottom: f64,
    pub left: f64,
    pub right: f64,
}

impl Bars {
    pub fn is_none(&self) -> bool {
        *self == Bars::default()
    }

    /// The part of the source picture to keep, `width` by `height` pixels, for
    /// a file that is turned `rotation` degrees clockwise to stand upright.
    /// `None` when nothing is cut.
    pub fn crop(&self, width: u32, height: u32, rotation: i64) -> Option<CropRect> {
        if self.is_none() {
            return None;
        }
        let [top, bottom, left, right] = match rotation.rem_euclid(360) {
            90 => [self.right, self.left, self.top, self.bottom],
            180 => [self.bottom, self.top, self.right, self.left],
            270 => [self.left, self.right, self.bottom, self.top],
            _ => [self.top, self.bottom, self.left, self.right],
        };
        // Where the kept part begins and how long it is, both even.
        let span = |before: f64, after: f64, length: u32| {
            let pixels = |part: f64| (part * f64::from(length) - 1e-6).ceil().max(0.0) as u32;
            let start = pixels(before).next_multiple_of(2);
            let size = length.saturating_sub(pixels(after)).saturating_sub(start) & !1;
            (size >= 2).then_some((start, size))
        };
        let (x, width) = span(left, right, width)?;
        let (y, height) = span(top, bottom, height)?;
        Some(CropRect {
            x,
            y,
            width,
            height,
        })
    }
}

// The parts are ratios of pixel counts, never NaN.
impl Eq for Bars {}

/// A rectangle of the source picture, before rotation and pixel shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CropRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// The form the player's `video-crop` option takes.
impl std::fmt::Display for CropRect {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(out, "{}x{}+{}+{}", self.width, self.height, self.x, self.y)
    }
}

/// The bars of a file, and the rectangle they came to, so that the next open
/// can cut before the first frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FoundBars {
    pub bars: Bars,
    pub rect: Option<CropRect>,
}

/// The pixels of bar on each side of one picture's content.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Edges {
    top: u32,
    bottom: u32,
    left: u32,
    right: u32,
}

/// The bars around the content of one BGRA picture, or `None` when the
/// picture says nothing: all dark, or with too little in it.
fn edges(width: u32, height: u32, bgra: &[u8]) -> Option<Edges> {
    let (w, h) = (width as usize, height as usize);
    if w == 0 || h == 0 || bgra.len() < w * h * 4 {
        return None;
    }
    let mut rows = vec![0usize; h];
    let mut columns = vec![0usize; w];
    for (y, row) in bgra.chunks_exact(w * 4).take(h).enumerate() {
        for (x, pixel) in row.as_chunks::<4>().0.iter().enumerate() {
            let [b, g, r] = [pixel[0], pixel[1], pixel[2]].map(u32::from);
            if (18 * b + 183 * g + 55 * r) >> 8 > DARK {
                rows[y] += 1;
                columns[x] += 1;
            }
        }
    }
    // Content is more than 0.5% of a line.
    let span = |counts: &[usize], across: usize| {
        let content = |count: &usize| count * 200 > across;
        let first = counts.iter().position(content)?;
        let last = counts.iter().rposition(content)?;
        Some((first, last))
    };
    let (top, last_row) = span(&rows, w)?;
    let (left, last_column) = span(&columns, h)?;
    let area = (last_row - top + 1) * (last_column - left + 1);
    if area * 5 < w * h {
        return None;
    }
    Some(Edges {
        top: top as u32,
        bottom: (h - 1 - last_row) as u32,
        left: left as u32,
        right: (w - 1 - last_column) as u32,
    })
}

/// Gathers pictures of one video and decides its bars.
#[derive(Debug, Default)]
pub struct BarFinder {
    size: Option<(u32, u32)>,
    counted: Vec<Edges>,
    /// Times of the pictures already looked at.
    seen: BTreeSet<u64>,
    published: Option<Bars>,
}

impl BarFinder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Start from a result found before, which later pictures may shrink.
    pub fn seeded(bars: Bars) -> Self {
        Self {
            published: Some(bars),
            ..Self::default()
        }
    }

    /// Look at the picture found at `time_ms`. A time already seen, or a
    /// picture of another size than the first, is ignored. True when the
    /// published result changed.
    pub fn add(&mut self, time_ms: u64, width: u32, height: u32, bgra: &[u8]) -> bool {
        if width == 0 || height == 0 {
            return false;
        }
        if *self.size.get_or_insert((width, height)) != (width, height) {
            return false;
        }
        if !self.seen.insert(time_ms) {
            return false;
        }
        let Some(edges) = edges(width, height, bgra) else {
            return false;
        };
        self.counted.push(edges);
        self.shrink()
    }

    /// How many pictures counted.
    pub fn counted(&self) -> usize {
        self.counted.len()
    }

    /// The result, once [`Self::finish`] has made one.
    pub fn result(&self) -> Option<Bars> {
        self.published
    }

    /// The survey is over: publish what the pictures so far say.
    pub fn finish(&mut self) -> Bars {
        if let Some(bars) = self.published {
            return bars;
        }
        let bars = self.decide();
        self.published = Some(bars);
        bars
    }

    /// The bar a side has in the pictures where it is thinnest, as a part
    /// of the picture and with a pixel of margin to leave no dark line.
    fn thinnest(&self, side: fn(&Edges) -> u32, length: u32) -> Option<(u32, f64)> {
        let least = self.counted.iter().map(side).min()?;
        // Less than 1.5% of the picture is not worth cutting.
        let fraction = if u64::from(least) * 200 < u64::from(length) * 3 {
            0.0
        } else {
            f64::from(least + 1) / f64::from(length)
        };
        Some((least, fraction))
    }

    fn decide(&self) -> Bars {
        let Some((width, height)) = self.size else {
            return Bars::default();
        };
        let side = |of: fn(&Edges) -> u32, length: u32| {
            let Some((least, fraction)) = self.thinnest(of, length) else {
                return 0.0;
            };
            let agreeing = self
                .counted
                .iter()
                .filter(|edges| of(edges) <= least + 1)
                .count();
            if agreeing >= AGREEING && agreeing * 5 >= self.counted.len() * 2 {
                fraction
            } else {
                0.0
            }
        };
        Bars {
            top: side(|e| e.top, height),
            bottom: side(|e| e.bottom, height),
            left: side(|e| e.left, width),
            right: side(|e| e.right, width),
        }
    }

    /// Bring a published result down to what the newest pictures allow.
    fn shrink(&mut self) -> bool {
        let (Some(before), Some((width, height))) = (self.published, self.size) else {
            return false;
        };
        let side = |now: f64, of: fn(&Edges) -> u32, length: u32| {
            self.thinnest(of, length)
                .map_or(now, |(_, fraction)| now.min(fraction))
        };
        let after = Bars {
            top: side(before.top, |e| e.top, height),
            bottom: side(before.bottom, |e| e.bottom, height),
            left: side(before.left, |e| e.left, width),
            right: side(before.right, |e| e.right, width),
        };
        self.published = Some(after);
        after != before
    }
}

/// What a survey has to tell.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BarsReport {
    /// The bars to cut.
    pub bars: Bars,
    /// How many pictures say so.
    pub counted: usize,
    /// Enough to remember for the file: enough pictures count, or it changes
    /// a result that was remembered.
    pub keep: bool,
}

/// The survey of one video: which places to look at, and what came of it.
/// It outlives the decoder that feeds it, so nothing is looked at twice.
#[derive(Debug, Default)]
pub struct BarSurvey {
    finder: BarFinder,
    duration_ms: u64,
    point: usize,
    asked: BTreeSet<u64>,
    told: Option<BarsReport>,
    remembered: bool,
}

impl BarSurvey {
    pub fn new(duration_ms: u64) -> Self {
        Self {
            duration_ms,
            ..Self::default()
        }
    }

    /// A result found before. Nothing is looked for; pictures that come by
    /// may still shrink it.
    pub fn remembered(bars: Bars) -> Self {
        let report = BarsReport {
            bars,
            counted: 0,
            keep: true,
        };
        Self {
            finder: BarFinder::seeded(bars),
            told: Some(report),
            remembered: true,
            ..Self::default()
        }
    }

    /// Whether there is a result.
    pub fn is_over(&self) -> bool {
        self.finder.result().is_some()
    }

    /// The position to fetch next, given the video's keyframes; `None` once
    /// the survey is over.
    pub fn next_request(&mut self, keyframes: &[u64]) -> Option<u64> {
        while !self.is_over() {
            let enough = self.point >= SURVEY_FIRST && self.finder.counted() >= SURVEY_ENOUGH;
            let Some(&percent) = SURVEY_PERCENT.get(self.point).filter(|_| !enough) else {
                self.finder.finish();
                break;
            };
            let at = (u128::from(self.duration_ms) * u128::from(percent) / 100) as u64;
            let request = request_near(keyframes, at);
            if !self.asked.contains(&request) {
                return Some(request);
            }
            self.point += 1;
        }
        None
    }

    /// The position handed out was fetched, or could not be.
    pub fn looked(&mut self, request: u64) {
        if self.asked.insert(request) {
            self.point += 1;
        }
    }

    pub fn add(&mut self, time_ms: u64, width: u32, height: u32, bgra: &[u8]) {
        self.finder.add(time_ms, width, height, bgra);
    }

    /// No more pictures are to be had: settle for what there is.
    pub fn give_up(&mut self) {
        self.finder.finish();
    }

    /// The result, when it is not the one last returned here.
    pub fn news(&mut self) -> Option<BarsReport> {
        let bars = self.finder.result()?;
        if self.told.is_some_and(|told| told.bars == bars) {
            return None;
        }
        let counted = self.finder.counted();
        let report = BarsReport {
            bars,
            counted,
            keep: self.remembered || counted >= SURVEY_ENOUGH,
        };
        self.told = Some(report);
        Some(report)
    }
}

#[cfg(test)]
#[path = "bars_tests.rs"]
mod tests;
