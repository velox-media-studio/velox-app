//! Subtitles found beside a video on a network source that were not fetched
//! on their own, for a UI to list and fetch.

use velox_session::{SkipReason, SubtitleOffer};

use crate::{session_error, FfiPlayerSession, VeloxFfiError};

/// What a subtitle file holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiSubtitleFileKind {
    Text,
    /// Pictures, in a `.sup` file.
    Pgs,
    /// Pictures, in an `.idx` and `.sub` pair.
    VobSub,
}

/// Why a subtitle was not fetched on its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiSubtitleSkipReason {
    /// Pictures in a language that is not among the preferred ones.
    LanguageNotPreferred,
    /// Fetching it would pass the total fetched on its own for one video.
    OverDownloadLimit,
    /// Larger than a subtitle file may be; asking for it fails too.
    TooLarge,
    /// Reading it failed; asking again may work.
    Failed,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiCompanionSubtitle {
    /// Identifies it to `download_companion_subtitle`. Relative to the
    /// video's folder.
    pub path: String,
    /// The file name.
    pub name: String,
    pub title: String,
    pub language: Option<String>,
    pub kind: FfiSubtitleFileKind,
    /// `None` when the source does not tell.
    pub size_bytes: Option<u64>,
    pub reason: FfiSubtitleSkipReason,
    /// Set while it is being fetched on request.
    pub downloaded_bytes: Option<u64>,
}

impl From<SubtitleOffer> for FfiCompanionSubtitle {
    fn from(offer: SubtitleOffer) -> Self {
        let subtitle = offer.subtitle;
        let name = subtitle.path.rsplit('/').next().unwrap_or(&subtitle.path);
        let extension = name.rsplit_once('.').map(|(_, ext)| ext);
        let kind = match extension {
            Some(ext) if ext.eq_ignore_ascii_case("sup") => FfiSubtitleFileKind::Pgs,
            Some(ext) if ext.eq_ignore_ascii_case("idx") => FfiSubtitleFileKind::VobSub,
            _ => FfiSubtitleFileKind::Text,
        };
        Self {
            name: name.to_string(),
            kind,
            path: subtitle.path,
            title: subtitle.title,
            language: subtitle.language,
            size_bytes: subtitle.size_bytes,
            reason: match subtitle.reason {
                SkipReason::LanguageNotPreferred => FfiSubtitleSkipReason::LanguageNotPreferred,
                SkipReason::OverDownloadLimit => FfiSubtitleSkipReason::OverDownloadLimit,
                SkipReason::TooLarge => FfiSubtitleSkipReason::TooLarge,
                SkipReason::Failed => FfiSubtitleSkipReason::Failed,
            },
            downloaded_bytes: offer.downloaded_bytes,
        }
    }
}

#[uniffi::export]
impl FfiPlayerSession {
    /// The subtitle files found beside the open video that are not among its
    /// tracks. Empty for a local file, and until the folder has been listed.
    /// Returns at once; while one is being fetched, ask again to follow it.
    pub fn companion_subtitles(&self) -> Vec<FfiCompanionSubtitle> {
        let offers = self.inner.companion_subtitle_offers();
        offers.into_iter().map(Into::into).collect()
    }

    /// Fetches one of `companion_subtitles` and selects it. Blocks until it is
    /// shown, so call it off the main thread. Asking for another one cancels
    /// this one. Fails with the reason: the source cannot be reached, the file
    /// is too large or broken, or `Cancelled` after
    /// `cancel_companion_download`, `stop` or another open.
    pub fn download_companion_subtitle(&self, path: String) -> Result<(), VeloxFfiError> {
        self.inner
            .download_companion_subtitle(&path)
            .map_err(session_error)
    }

    /// Stops the fetch of `path`. Without one under way, nothing happens.
    pub fn cancel_companion_download(&self, path: String) -> Result<(), VeloxFfiError> {
        self.inner
            .cancel_companion_download(&path)
            .map_err(session_error)
    }
}
