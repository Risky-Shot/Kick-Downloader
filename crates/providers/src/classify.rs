//! Source classification. Channel URLs, playback pages, media URLs and local
//! files are distinct inputs.

use std::path::Path;

use kickdl_core::{AppError, Result};
use serde::{Deserialize, Serialize};
use url::Url;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SourceInput {
    Channel {
        provider: String,
        slug: String,
        url: String,
    },
    VodPage {
        provider: String,
        channel: String,
        id: String,
        url: String,
    },
    ClipPage {
        provider: String,
        id: String,
        url: String,
    },
    HlsPlaylist {
        url: String,
    },
    DirectMp4 {
        url: String,
    },
    LocalFile {
        path: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelRef {
    pub provider: String,
    pub slug: String,
    pub url: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KickMediaKind {
    Vod,
    Clip,
}

/// Public metadata returned when a Kick VOD page is resolved to its HLS
/// recording playlist.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KickVodMetadata {
    pub id: String,
    pub channel_slug: String,
    pub channel_name: String,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_seconds: Option<u64>,
    pub status: String,
    pub is_live: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start_time: Option<String>,
    pub page_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ResolvedSource {
    HlsPlaylist {
        url: String,
    },
    KickVod {
        url: String,
        metadata: KickVodMetadata,
    },
    DirectMp4 {
        url: String,
    },
    LocalFile {
        path: String,
    },
    Channel {
        channel: ChannelRef,
    },
    UnsupportedPage {
        provider: String,
        media_type: KickMediaKind,
        page_url: String,
        recovery: String,
    },
}

fn is_kick_host(host: &str) -> bool {
    let lower = host.to_ascii_lowercase();
    lower == "kick.com" || lower.ends_with(".kick.com")
}

fn non_empty_segments(path: &str) -> Vec<&str> {
    path.split('/').filter(|s| !s.is_empty()).collect()
}

/// Classify a source string without network I/O.
pub fn classify_source(input: &str) -> Result<SourceInput> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err(AppError::invalid_request("source must not be empty"));
    }
    let path = Path::new(trimmed);
    if path.exists() && path.is_file() {
        return Ok(SourceInput::LocalFile {
            path: trimmed.to_string(),
        });
    }
    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        let url = Url::parse(trimmed)
            .map_err(|_| AppError::invalid_request("source is not a valid URL"))?;
        let host = url
            .host_str()
            .ok_or_else(|| AppError::invalid_request("URL has no host"))?;
        let host_lower = host.to_ascii_lowercase();
        let segments = non_empty_segments(url.path());
        let lower_path = url.path().to_ascii_lowercase();

        // Media URLs on Kick subdomains (for example stream.kick.com) are
        // playlists, not channel pages. Check the extension before page hosts.
        if lower_path.ends_with(".m3u8") {
            return Ok(SourceInput::HlsPlaylist {
                url: trimmed.to_string(),
            });
        }
        if lower_path.ends_with(".mp4") {
            return Ok(SourceInput::DirectMp4 {
                url: trimmed.to_string(),
            });
        }

        if is_kick_host(&host_lower) {
            // clips.kick.com/clips/{id}
            if host_lower == "clips.kick.com" {
                if let Some(pos) = segments.iter().position(|s| *s == "clips") {
                    if let Some(id) = segments.get(pos + 1) {
                        return Ok(SourceInput::ClipPage {
                            provider: "kick".to_string(),
                            id: (*id).to_string(),
                            url: trimmed.to_string(),
                        });
                    }
                }
                return Err(AppError::invalid_request(
                    "unrecognized Kick clips URL; expected https://clips.kick.com/clips/{id}",
                ));
            }
            if lower_path.starts_with("/video/") {
                let id = segments
                    .get(1)
                    .copied()
                    .ok_or_else(|| AppError::invalid_request("Kick VOD URL has no id"))?;
                return Ok(SourceInput::VodPage {
                    provider: "kick".to_string(),
                    channel: String::new(),
                    id: id.to_string(),
                    url: trimmed.to_string(),
                });
            }
            if segments.len() >= 2 && segments[1] == "videos" {
                let id = segments
                    .get(2)
                    .copied()
                    .ok_or_else(|| AppError::invalid_request("Kick VOD URL has no id"))?;
                return Ok(SourceInput::VodPage {
                    provider: "kick".to_string(),
                    channel: segments[0].to_string(),
                    id: id.to_string(),
                    url: trimmed.to_string(),
                });
            }
            if segments.len() >= 2 && segments[1] == "clips" {
                let id = segments
                    .get(2)
                    .copied()
                    .ok_or_else(|| AppError::invalid_request("Kick clip URL has no id"))?;
                return Ok(SourceInput::ClipPage {
                    provider: "kick".to_string(),
                    id: id.to_string(),
                    url: trimmed.to_string(),
                });
            }
            // Some Kick VOD links use /{channel}?video={uuid}.
            if url.query().map(|q| q.contains("video=")).unwrap_or(false) && !segments.is_empty() {
                let pairs: Vec<(String, String)> = url
                    .query_pairs()
                    .map(|(k, v)| (k.to_string(), v.to_string()))
                    .collect();
                if let Some((_, id)) = pairs.iter().find(|(k, _)| k == "video") {
                    return Ok(SourceInput::VodPage {
                        provider: "kick".to_string(),
                        channel: segments[0].to_string(),
                        id: id.clone(),
                        url: trimmed.to_string(),
                    });
                }
            }
            if segments.is_empty() {
                return Err(AppError::invalid_request(
                    "Kick channel URL needs a channel slug",
                ));
            }
            // Special path prefixes are not channel slugs.
            if matches!(
                segments[0],
                "categories" | "following" | "browse" | "search" | "settings" | "login" | "signup"
            ) {
                return Err(AppError::invalid_request(
                    "this Kick page is not a channel, VOD or clip source",
                ));
            }
            return Ok(SourceInput::Channel {
                provider: "kick".to_string(),
                slug: segments[0].to_string(),
                url: format!("https://kick.com/{}", segments[0]),
            });
        }

        return Err(AppError::invalid_request(
            "unrecognized URL: expected an HLS .m3u8 playlist, a direct .mp4, or a supported Kick page",
        ));
    }
    // Reject strings that look like URLs with unsupported schemes.
    if trimmed.contains("://") {
        return Err(AppError::invalid_request(
            "unsupported URL scheme; use https://",
        ));
    }
    Err(AppError::invalid_request(format!(
        "source '{trimmed}' is not an existing local file or URL"
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_distinct_inputs() {
        assert!(matches!(
            classify_source("https://kick.com/example").unwrap(),
            SourceInput::Channel { slug, .. } if slug == "example"
        ));
        assert!(matches!(
            classify_source("https://kick.com/example/videos/abc-123").unwrap(),
            SourceInput::VodPage { channel, id, .. } if channel == "example" && id == "abc-123"
        ));
        assert!(matches!(
            classify_source("https://stream.kick.com/abc/ivs/master.m3u8").unwrap(),
            SourceInput::HlsPlaylist { .. }
        ));
        assert!(matches!(
            classify_source("https://kick.com/example/clips/clip_01abc").unwrap(),
            SourceInput::ClipPage { id, .. } if id == "clip_01abc"
        ));
        assert!(matches!(
            classify_source("https://clips.kick.com/clips/clip_01abc").unwrap(),
            SourceInput::ClipPage { id, .. } if id == "clip_01abc"
        ));
        assert!(matches!(
            classify_source("https://cdn.example.com/vod.m3u8?token=secret").unwrap(),
            SourceInput::HlsPlaylist { .. }
        ));
        assert!(matches!(
            classify_source("https://cdn.example.com/clip.mp4").unwrap(),
            SourceInput::DirectMp4 { .. }
        ));
        assert!(classify_source("https://kick.com/categories").is_err());
        assert!(classify_source("not-a-source").is_err());
    }
}
