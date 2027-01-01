pub mod artwork;
pub mod matching;
pub mod nfo;
pub mod tmdb;

pub use velox_naming::{naming, parser, quality};

pub use artwork::{
    find_episode_images, find_movie_images, find_season_images, find_show_images, ImageError,
    ImageStore, StoredImage, MAX_CONCURRENT_DOWNLOADS, MAX_IMAGE_BYTES, MAX_IMAGE_PIXELS,
};
pub use matching::{
    map_running_numbers, match_media, normalize_title, Candidate, ExternalSource, MappedEpisode,
    MatchDataSource, MatchDecision, MatchKind, MatchQuery, MatchReason, SourceCandidate,
    SourceDetails,
};
pub use nfo::{
    parse_nfo_bytes, parse_nfo_documents, parse_nfo_xml, NfoActor, NfoError, NfoMetadata,
    NfoRootKind,
};
pub use tmdb::{
    image_url_for_width, SeasonScrapeBundle, TmdbClient, TmdbConfig, TmdbError, TmdbSearchResult,
    TMDB_ATTRIBUTION,
};
pub use velox_naming::{
    base_file_stem, file_badges, folder_film_title, is_capture_folder, is_capture_stem,
    is_descriptive_title, is_dvd_stem, is_number_title, parse_folder, parse_media_filename,
    quality_from_name, season_folder_title, Confidence, ExternalIds, ExtraKind, Numbering,
    ParsedFilename, ParsedKind, ParsedMedia, ParsedTitle, ReleaseInfo, TitleOrigin, TitleScript,
};
