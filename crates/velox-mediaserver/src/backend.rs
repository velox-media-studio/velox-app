//! Server-family differences (authorization headers, endpoint paths, query casing, fields).
//!
//! Everything that differs between Jellyfin and Emby lives in this module so the
//! HTTP client and response parser remain shared.

use crate::error::MediaServerError;
use crate::types::{ClientOptions, ServerKind, Session};
use crate::url_util::encode_path_segment;

/// Internal backend flavor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Backend {
    Jellyfin,
    Emby,
}

impl Backend {
    /// Detects the backend from the public ProductName field, which Emby leaves out.
    pub(crate) fn from_product_name(product_name: &str) -> Option<Self> {
        let lower = product_name.to_ascii_lowercase();
        if lower.contains("jellyfin") {
            Some(Self::Jellyfin)
        } else if lower.contains("emby") {
            Some(Self::Emby)
        } else {
            None
        }
    }

    pub(crate) fn kind(self) -> ServerKind {
        match self {
            Self::Jellyfin => ServerKind::Jellyfin,
            Self::Emby => ServerKind::Emby,
        }
    }

    /// Percent-encodes an authorization value so quotes, commas, spaces, and non-ASCII
    /// device names remain safe in an HTTP header. Jellyfin and Emby decode these values.
    pub(crate) fn encode_auth_value(value: &str) -> String {
        const HEX: &[u8; 16] = b"0123456789ABCDEF";
        let mut out = String::with_capacity(value.len());
        for byte in value.bytes() {
            if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
                out.push(byte as char);
            } else {
                out.push('%');
                out.push(HEX[(byte >> 4) as usize] as char);
                out.push(HEX[(byte & 0x0F) as usize] as char);
            }
        }
        out
    }

    /// Builds the authorization header value. The Jellyfin token is carried in the
    /// `MediaBrowser` header; Emby carries the token in `X-Emby-Token` instead.
    pub(crate) fn authorization_value(
        self,
        options: &ClientOptions,
        session: Option<&Session>,
        include_token: bool,
    ) -> String {
        let client = Self::encode_auth_value("Velox");
        let device = Self::encode_auth_value(&options.device_name);
        let device_id = Self::encode_auth_value(&options.device_id);
        let version = Self::encode_auth_value(&options.client_version);
        match self {
            Self::Jellyfin => {
                let mut parts = vec![
                    format!("Client=\"{client}\""),
                    format!("Device=\"{device}\""),
                    format!("DeviceId=\"{device_id}\""),
                    format!("Version=\"{version}\""),
                ];
                if include_token {
                    if let Some(session) = session {
                        parts.push(format!(
                            "Token=\"{}\"",
                            Self::encode_auth_value(&session.token)
                        ));
                    }
                }
                format!("MediaBrowser {}", parts.join(", "))
            }
            Self::Emby => {
                let mut parts = Vec::new();
                if let Some(session) = session {
                    parts.push(format!(
                        "UserId=\"{}\"",
                        Self::encode_auth_value(&session.user_id)
                    ));
                }
                parts.push(format!("Client=\"{client}\""));
                parts.push(format!("Device=\"{device}\""));
                parts.push(format!("DeviceId=\"{device_id}\""));
                parts.push(format!("Version=\"{version}\""));
                format!("Emby {}", parts.join(", "))
            }
        }
    }

    /// Returns headers for an authenticated (or anonymous) request.
    pub(crate) fn auth_headers(
        self,
        options: &ClientOptions,
        session: Option<&Session>,
        include_token: bool,
    ) -> Vec<(String, String)> {
        let mut headers = vec![(
            "Authorization".to_string(),
            self.authorization_value(options, session, include_token),
        )];
        if include_token && self == Self::Emby {
            if let Some(session) = session {
                headers.push(("X-Emby-Token".to_string(), session.token.clone()));
            }
        }
        headers
    }

    /// Converts canonical camelCase query keys to the capitalization documented by
    /// each family. Jellyfin OpenAPI uses camelCase; Emby docs use PascalCase.
    pub(crate) fn finalize_query(self, pairs: Vec<(String, String)>) -> Vec<(String, String)> {
        match self {
            Self::Jellyfin => pairs,
            Self::Emby => pairs
                .into_iter()
                .map(|(key, mut value)| {
                    // Emby lists only one version of an item unless asked for the rest.
                    if key == "fields" && value.split(',').any(|field| field == "MediaSources") {
                        value.push_str(",AlternateMediaSources");
                    }
                    (capitalize_first(&key), value)
                })
                .collect(),
        }
    }

    pub(crate) fn login_path(self) -> &'static str {
        "/Users/AuthenticateByName"
    }

    pub(crate) fn quick_connect_supported(self) -> bool {
        matches!(self, Self::Jellyfin)
    }

    pub(crate) fn quick_connect_initiate_path(self) -> &'static str {
        "/QuickConnect/Initiate"
    }

    pub(crate) fn quick_connect_connect_path(self) -> &'static str {
        "/QuickConnect/Connect"
    }

    pub(crate) fn quick_connect_auth_path(self) -> &'static str {
        "/Users/AuthenticateWithQuickConnect"
    }

    pub(crate) fn logout_path(self) -> &'static str {
        "/Sessions/Logout"
    }

    pub(crate) fn libraries_request(
        self,
        user_id: &str,
    ) -> Result<(String, Vec<(String, String)>), MediaServerError> {
        match self {
            Self::Jellyfin => Ok((
                "/UserViews".to_string(),
                vec![("userId".to_string(), user_id.to_string())],
            )),
            Self::Emby => Ok((
                format!("/Users/{}/Views", encode_path_segment(user_id)?),
                vec![("includeExternalContent".to_string(), "true".to_string())],
            )),
        }
    }

    pub(crate) fn items_request(
        self,
        user_id: &str,
    ) -> Result<(String, Vec<(String, String)>), MediaServerError> {
        match self {
            Self::Jellyfin => Ok((
                "/Items".to_string(),
                vec![("userId".to_string(), user_id.to_string())],
            )),
            Self::Emby => Ok((
                format!("/Users/{}/Items", encode_path_segment(user_id)?),
                Vec::new(),
            )),
        }
    }

    pub(crate) fn item_detail_request(
        self,
        user_id: &str,
        item_id: &str,
    ) -> Result<(String, Vec<(String, String)>), MediaServerError> {
        match self {
            Self::Jellyfin => Ok((
                format!("/Items/{}", encode_path_segment(item_id)?),
                vec![("userId".to_string(), user_id.to_string())],
            )),
            Self::Emby => Ok((
                format!(
                    "/Users/{}/Items/{}",
                    encode_path_segment(user_id)?,
                    encode_path_segment(item_id)?
                ),
                Vec::new(),
            )),
        }
    }

    pub(crate) fn resume_request(
        self,
        user_id: &str,
    ) -> Result<(String, Vec<(String, String)>), MediaServerError> {
        match self {
            Self::Jellyfin => Ok((
                "/UserItems/Resume".to_string(),
                vec![("userId".to_string(), user_id.to_string())],
            )),
            Self::Emby => Ok((
                format!("/Users/{}/Items/Resume", encode_path_segment(user_id)?),
                Vec::new(),
            )),
        }
    }

    pub(crate) fn latest_request(
        self,
        user_id: &str,
    ) -> Result<(String, Vec<(String, String)>), MediaServerError> {
        match self {
            Self::Jellyfin => Ok((
                "/Items/Latest".to_string(),
                vec![("userId".to_string(), user_id.to_string())],
            )),
            Self::Emby => Ok((
                format!("/Users/{}/Items/Latest", encode_path_segment(user_id)?),
                Vec::new(),
            )),
        }
    }

    pub(crate) fn seasons_request(
        self,
        user_id: &str,
        series_id: &str,
    ) -> Result<(String, Vec<(String, String)>), MediaServerError> {
        let path = format!("/Shows/{}/Seasons", encode_path_segment(series_id)?);
        Ok((path, vec![("userId".to_string(), user_id.to_string())]))
    }

    pub(crate) fn episodes_request(
        self,
        user_id: &str,
        series_id: &str,
    ) -> Result<(String, Vec<(String, String)>), MediaServerError> {
        let path = format!("/Shows/{}/Episodes", encode_path_segment(series_id)?);
        Ok((path, vec![("userId".to_string(), user_id.to_string())]))
    }

    pub(crate) fn next_up_request(self, user_id: &str) -> (String, Vec<(String, String)>) {
        (
            "/Shows/NextUp".to_string(),
            vec![("userId".to_string(), user_id.to_string())],
        )
    }

    pub(crate) fn playback_info_request(
        self,
        user_id: &str,
        item_id: &str,
    ) -> Result<(String, Vec<(String, String)>), MediaServerError> {
        let path = format!("/Items/{}/PlaybackInfo", encode_path_segment(item_id)?);
        match self {
            Self::Jellyfin => Ok((path, vec![("userId".to_string(), user_id.to_string())])),
            Self::Emby => Ok((path, Vec::new())),
        }
    }

    pub(crate) fn image_path(
        self,
        item_id: &str,
        image_type: &str,
        index: Option<u32>,
    ) -> Result<String, MediaServerError> {
        let encoded_item = encode_path_segment(item_id)?;
        Ok(match index {
            Some(index) => format!("/Items/{encoded_item}/Images/{image_type}/{index}"),
            None => format!("/Items/{encoded_item}/Images/{image_type}"),
        })
    }

    pub(crate) fn media_segments_path(self, item_id: &str) -> Result<String, MediaServerError> {
        Ok(format!("/MediaSegments/{}", encode_path_segment(item_id)?))
    }

    pub(crate) fn media_segments_supported(self) -> bool {
        matches!(self, Self::Jellyfin)
    }

    pub(crate) fn stream_path(
        self,
        item_id: &str,
        audio_only: bool,
    ) -> Result<String, MediaServerError> {
        let encoded_item = encode_path_segment(item_id)?;
        Ok(if audio_only {
            format!("/Audio/{encoded_item}/stream")
        } else {
            format!("/Videos/{encoded_item}/stream")
        })
    }

    pub(crate) fn subtitle_fallback_path(
        self,
        item_id: &str,
        media_source_id: &str,
        stream_index: i32,
        format: &str,
    ) -> Result<String, MediaServerError> {
        Ok(format!(
            "/Videos/{}/{}/Subtitles/{stream_index}/Stream.{}",
            encode_path_segment(item_id)?,
            encode_path_segment(media_source_id)?,
            encode_path_segment(format)?
        ))
    }

    pub(crate) fn played_request(
        self,
        user_id: &str,
        item_id: &str,
    ) -> Result<(String, Vec<(String, String)>), MediaServerError> {
        match self {
            Self::Jellyfin => Ok((
                format!("/UserPlayedItems/{}", encode_path_segment(item_id)?),
                vec![("userId".to_string(), user_id.to_string())],
            )),
            Self::Emby => Ok((
                format!(
                    "/Users/{}/PlayedItems/{}",
                    encode_path_segment(user_id)?,
                    encode_path_segment(item_id)?
                ),
                Vec::new(),
            )),
        }
    }

    pub(crate) fn current_user_request(self, user_id: &str) -> Result<String, MediaServerError> {
        match self {
            Self::Jellyfin => Ok("/Users/Me".to_string()),
            Self::Emby => Ok(format!("/Users/{}", encode_path_segment(user_id)?)),
        }
    }

    pub(crate) fn playback_start_path(self) -> &'static str {
        "/Sessions/Playing"
    }

    pub(crate) fn playback_progress_path(self) -> &'static str {
        "/Sessions/Playing/Progress"
    }

    pub(crate) fn playback_stopped_path(self) -> &'static str {
        "/Sessions/Playing/Stopped"
    }

    pub(crate) fn stop_transcode_path(self) -> &'static str {
        "/Videos/ActiveEncodings"
    }

    /// Extracts the transcode URL field from a MediaSourceInfo JSON object.
    pub(crate) fn transcoding_url(self, source: &serde_json::Value) -> Option<String> {
        match self {
            Self::Jellyfin | Self::Emby => source
                .get("TranscodingUrl")
                .and_then(serde_json::Value::as_str)
                .filter(|value| !value.is_empty())
                .map(str::to_owned),
        }
    }
}

fn capitalize_first(value: &str) -> String {
    let mut chars = value.chars();
    match chars.next() {
        Some(first) => {
            let mut out = String::with_capacity(value.len());
            out.push(first.to_ascii_uppercase());
            out.push_str(chars.as_str());
            out
        }
        None => String::new(),
    }
}
