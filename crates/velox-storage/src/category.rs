//! Deciding which titles are animation.

use unicode_normalization::UnicodeNormalization;

/// Genre names that mean animation, lowercase and in composed form.
const ANIMATION_GENRES: &[&str] = &[
    "animation",
    "anime",
    "animated",
    "cartoon",
    "动画",
    "动画片",
    "動畫",
    "動畫片",
    "动漫",
    "動漫",
    "卡通",
    "アニメ",
    "アニメーション",
    "애니메이션",
    "animación",
    "animazione",
    "animação",
    "animatie",
    "animacja",
    "animasyon",
    "animasi",
    "мультфильм",
    "анимация",
    "แอนิเมชัน",
    "hoạt hình",
    "phim hoạt hình",
    "رسوم متحركة",
];

/// Whether a genre name means animation. Genre names are free text in the
/// language of whoever described the title, so this is decided once, when the
/// genres of a title are written.
pub(crate) fn is_animation_genre(genre: &str) -> bool {
    // Compatibility composition also folds half-width kana and full-width
    // letters.
    let name: String = genre.nfkc().collect::<String>().trim().to_lowercase();
    ANIMATION_GENRES.contains(&name.as_str())
}
