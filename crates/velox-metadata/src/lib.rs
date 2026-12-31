pub mod artwork;
pub mod matching;
pub mod naming;
pub mod nfo;
pub mod parser;
pub mod quality;
pub mod tmdb;

pub use artwork::{
    find_episode_images, find_movie_images, find_season_images, find_show_images, ImageError,
    ImageStore, StoredImage, MAX_CONCURRENT_DOWNLOADS, MAX_IMAGE_BYTES, MAX_IMAGE_PIXELS,
};
pub use matching::{
    map_running_numbers, match_media, normalize_title, Candidate, ExternalSource, MappedEpisode,
    MatchDataSource, MatchDecision, MatchKind, MatchQuery, MatchReason, SourceCandidate,
    SourceDetails,
};
pub use naming::{
    base_file_stem, parse_folder, season_folder_title, Confidence, ExternalIds, ExtraKind,
    Numbering, ParsedKind, ParsedMedia, ParsedTitle, ReleaseInfo, TitleOrigin, TitleScript,
};
pub use nfo::{
    parse_nfo_bytes, parse_nfo_documents, parse_nfo_xml, NfoActor, NfoError, NfoMetadata,
    NfoRootKind,
};
pub use parser::{parse_media_filename, ParsedFilename};
pub use quality::{file_badges, quality_from_name};
pub use tmdb::{
    image_url_for_width, SeasonScrapeBundle, TmdbClient, TmdbConfig, TmdbError, TmdbSearchResult,
    TMDB_ATTRIBUTION,
};
