//! Deterministic HLS parser for master and completed media playlists.
//!
//! Extends the HLS tags required by the specification: EXTINF decimal
//! durations, media sequence, discontinuity, map, byte range, key detection,
//! master variants and associated audio renditions.

use std::collections::HashMap;

use kickdl_core::{AppError, Result};
use url::Url;

#[derive(Debug, Clone, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct ByteRange {
    pub length: u64,
    pub offset: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct ResolvedByteRange {
    pub offset: u64,
    pub length: u64,
}

impl ResolvedByteRange {
    pub fn end(&self) -> Option<u64> {
        self.offset.checked_add(self.length)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct InitSection {
    pub uri: String,
    pub byte_range: Option<ResolvedByteRange>,
}

#[derive(Debug, Clone)]
pub struct MasterVariant {
    pub uri: String,
    pub bandwidth: u64,
    pub resolution: Option<(u32, u32)>,
    pub codecs: Option<String>,
    pub audio_group: Option<String>,
    pub frame_rate: Option<f64>,
}

#[derive(Debug, Clone)]
pub struct AudioRendition {
    pub group_id: String,
    pub name: String,
    pub uri: Option<String>,
    pub default: bool,
    pub autoselect: bool,
    pub language: Option<String>,
}

#[derive(Debug, Clone)]
pub struct MasterPlaylist {
    pub variants: Vec<MasterVariant>,
    pub audio_renditions: Vec<AudioRendition>,
    pub base_url: String,
}

#[derive(Debug, Clone)]
pub struct MediaSegment {
    pub uri: String,
    pub duration_us: u64,
    pub sequence: u64,
    pub byte_range: Option<ResolvedByteRange>,
    pub discontinuity: bool,
    pub map: Option<InitSection>,
    pub title: Option<String>,
}

#[derive(Debug, Clone)]
pub struct MediaPlaylist {
    pub version: Option<u32>,
    pub target_duration_us: u64,
    pub media_sequence: u64,
    pub discontinuity_sequence: u64,
    pub endlist: bool,
    pub playlist_type: Option<String>,
    pub segments: Vec<MediaSegment>,
    pub base_url: String,
}

#[derive(Debug, Clone)]
pub enum ParsedPlaylist {
    Master(MasterPlaylist),
    Media(MediaPlaylist),
}

fn resolve_uri(base_url: &str, uri: &str) -> Result<String> {
    let base = Url::parse(base_url)
        .map_err(|e| AppError::invalid_request(format!("invalid playlist URL: {e}")))?;
    let joined = base
        .join(uri.trim())
        .map_err(|e| AppError::invalid_request(format!("invalid playlist URI: {e}")))?;
    Ok(joined.to_string())
}

/// Parse `EXTINF` duration text into checked microseconds with half-up
/// rounding at the seventh fractional digit.
pub fn parse_extinf_duration_us(text: &str, context: &str) -> Result<u64> {
    let value = text.trim();
    if value.is_empty() {
        return Err(AppError::invalid_request(format!(
            "empty EXTINF duration in {context}"
        )));
    }
    let (whole_text, fraction_text) = match value.split_once('.') {
        Some((w, f)) => (w, Some(f)),
        None => (value, None),
    };
    if whole_text.is_empty() || !whole_text.bytes().all(|b| b.is_ascii_digit()) {
        return Err(AppError::invalid_request(format!(
            "invalid EXTINF duration '{value}' in {context}"
        )));
    }
    let whole: u64 = whole_text.parse().map_err(|_| {
        AppError::invalid_request(format!("EXTINF duration overflow '{value}' in {context}"))
    })?;
    let mut micros = 0u64;
    if let Some(frac) = fraction_text {
        if frac.is_empty() || !frac.bytes().all(|b| b.is_ascii_digit()) {
            return Err(AppError::invalid_request(format!(
                "invalid EXTINF fraction '{value}' in {context}"
            )));
        }
        let digits = frac.as_bytes();
        for i in 0..6 {
            let digit = digits.get(i).map(|b| u64::from(b - b'0')).unwrap_or(0);
            micros = micros
                .checked_mul(10)
                .and_then(|v| v.checked_add(digit))
                .ok_or_else(|| AppError::invalid_request("EXTINF fraction overflow"))?;
        }
        if let Some(next) = digits.get(6) {
            if *next >= b'5' {
                micros = micros
                    .checked_add(1)
                    .ok_or_else(|| AppError::invalid_request("EXTINF fraction overflow"))?;
            }
        }
    }
    whole
        .checked_mul(1_000_000)
        .and_then(|v| v.checked_add(micros))
        .ok_or_else(|| {
            AppError::invalid_request(format!("EXTINF duration overflow '{value}' in {context}"))
        })
}

fn parse_attributes(input: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let mut chars = input.chars().peekable();
    loop {
        while let Some(c) = chars.peek() {
            if *c == ',' || c.is_whitespace() {
                chars.next();
            } else {
                break;
            }
        }
        let mut key = String::new();
        while let Some(c) = chars.peek() {
            if *c == '=' {
                chars.next();
                break;
            }
            if *c == ',' {
                break;
            }
            key.push(*c);
            chars.next();
        }
        if key.is_empty() {
            if chars.peek().is_none() {
                break;
            }
            continue;
        }
        let key = key.trim().to_ascii_uppercase();
        let mut value = String::new();
        if chars.peek() == Some(&'"') {
            chars.next();
            for c in chars.by_ref() {
                if c == '"' {
                    break;
                }
                value.push(c);
            }
        } else {
            while let Some(c) = chars.peek() {
                if *c == ',' {
                    break;
                }
                value.push(*c);
                chars.next();
            }
        }
        out.insert(key, value.trim().to_string());
    }
    out
}

fn parse_byte_range_spec(text: &str, context: &str) -> Result<ByteRange> {
    let trimmed = text.trim();
    let (length_text, offset_text) = match trimmed.split_once('@') {
        Some((l, o)) => (l, Some(o)),
        None => (trimmed, None),
    };
    let length: u64 = length_text.parse().map_err(|_| {
        AppError::invalid_request(format!("invalid byte range '{trimmed}' in {context}"))
    })?;
    if length == 0 {
        return Err(AppError::invalid_request(format!(
            "zero byte range length in {context}"
        )));
    }
    let offset = match offset_text {
        Some(o) => {
            let offset: u64 = o.parse().map_err(|_| {
                AppError::invalid_request(format!(
                    "invalid byte range offset '{trimmed}' in {context}"
                ))
            })?;
            Some(offset)
        }
        None => None,
    };
    Ok(ByteRange { length, offset })
}

/// Parse playlist bytes. `base_url` is the final URL used to resolve relative
/// URIs.
pub fn parse_playlist(bytes: &[u8], base_url: &str) -> Result<ParsedPlaylist> {
    let text = std::str::from_utf8(bytes)
        .map_err(|_| AppError::invalid_request("playlist is not valid UTF-8"))?;
    let lines: Vec<String> = text
        .lines()
        .map(|l| l.trim().trim_start_matches('\u{feff}').to_string())
        .filter(|l| !l.is_empty())
        .collect();
    if lines.first().map(String::as_str) != Some("#EXTM3U") {
        return Err(AppError::invalid_request(
            "playlist does not start with #EXTM3U",
        ));
    }
    let has_master_tag = lines
        .iter()
        .any(|l| l.starts_with("#EXT-X-STREAM-INF") || l.starts_with("#EXT-X-I-FRAME-STREAM-INF"));
    if has_master_tag {
        Ok(ParsedPlaylist::Master(parse_master_lines(
            &lines, base_url,
        )?))
    } else {
        Ok(ParsedPlaylist::Media(parse_media_lines(&lines, base_url)?))
    }
}

pub fn parse_master_playlist(bytes: &[u8], base_url: &str) -> Result<MasterPlaylist> {
    match parse_playlist(bytes, base_url)? {
        ParsedPlaylist::Master(master) => Ok(master),
        ParsedPlaylist::Media(_) => Err(AppError::invalid_request(
            "expected a master playlist but found a media playlist",
        )),
    }
}

pub fn parse_media_playlist(bytes: &[u8], base_url: &str) -> Result<MediaPlaylist> {
    match parse_playlist(bytes, base_url)? {
        ParsedPlaylist::Media(media) => Ok(media),
        ParsedPlaylist::Master(_) => Err(AppError::invalid_request(
            "expected a media playlist but found a master playlist",
        )),
    }
}

fn parse_master_lines(lines: &[String], base_url: &str) -> Result<MasterPlaylist> {
    let mut variants = Vec::new();
    let mut audio_renditions = Vec::new();
    let mut pending: Option<HashMap<String, String>> = None;
    for line in lines {
        if let Some(attrs_text) = line.strip_prefix("#EXT-X-STREAM-INF:") {
            pending = Some(parse_attributes(attrs_text));
        } else if let Some(attrs_text) = line.strip_prefix("#EXT-X-MEDIA:") {
            let attrs = parse_attributes(attrs_text);
            if attrs.get("TYPE").map(String::as_str) == Some("AUDIO") {
                let uri = match attrs.get("URI") {
                    Some(u) => Some(resolve_uri(base_url, u)?),
                    None => None,
                };
                audio_renditions.push(AudioRendition {
                    group_id: attrs.get("GROUP-ID").cloned().unwrap_or_default(),
                    name: attrs.get("NAME").cloned().unwrap_or_default(),
                    uri,
                    default: attrs.get("DEFAULT").map(String::as_str) == Some("YES"),
                    autoselect: attrs.get("AUTOSELECT").map(String::as_str) == Some("YES"),
                    language: attrs.get("LANGUAGE").cloned(),
                });
            }
        } else if line.starts_with('#') {
            if let Some(attrs) = &pending {
                if line.starts_with("#EXT-X-STREAM-INF") {
                    pending = None;
                } else {
                    let _ = attrs;
                }
            }
            continue;
        } else if let Some(attrs) = pending.take() {
            let bandwidth = attrs
                .get("BANDWIDTH")
                .and_then(|v| v.parse::<u64>().ok())
                .unwrap_or(0);
            let resolution = attrs.get("RESOLUTION").and_then(|v| {
                let (w, h) = v.split_once('x')?;
                Some((w.parse::<u32>().ok()?, h.parse::<u32>().ok()?))
            });
            variants.push(MasterVariant {
                uri: resolve_uri(base_url, line)?,
                bandwidth,
                resolution,
                codecs: attrs.get("CODECS").cloned(),
                audio_group: attrs.get("AUDIO").cloned(),
                frame_rate: attrs.get("FRAME-RATE").and_then(|v| v.parse().ok()),
            });
        }
    }
    if variants.is_empty() {
        return Err(AppError::invalid_request(
            "master playlist has no video variants",
        ));
    }
    Ok(MasterPlaylist {
        variants,
        audio_renditions,
        base_url: base_url.to_string(),
    })
}

fn parse_media_lines(lines: &[String], base_url: &str) -> Result<MediaPlaylist> {
    let mut version = None;
    let mut target_duration_us = 0u64;
    let mut media_sequence = 0u64;
    let mut discontinuity_sequence = 0u64;
    let mut endlist = false;
    let mut playlist_type = None;
    let mut encrypted = false;
    let mut segments = Vec::new();
    let mut current_map: Option<InitSection> = None;
    let mut pending_duration: Option<(u64, Option<String>)> = None;
    let mut pending_byte_range: Option<ByteRange> = None;
    let mut pending_discontinuity = false;
    // Track the end offset of the previous sub-range for each resource so
    // that omitted byte-range offsets resolve correctly.
    let mut previous_range_end: HashMap<String, u64> = HashMap::new();

    for line in lines {
        if let Some(v) = line.strip_prefix("#EXT-X-VERSION:") {
            version = v.trim().parse().ok();
        } else if let Some(v) = line.strip_prefix("#EXT-X-TARGETDURATION:") {
            let secs: u64 = v
                .trim()
                .parse()
                .map_err(|_| AppError::invalid_request("invalid EXT-X-TARGETDURATION value"))?;
            target_duration_us = secs
                .checked_mul(1_000_000)
                .ok_or_else(|| AppError::invalid_request("EXT-X-TARGETDURATION overflow"))?;
        } else if let Some(v) = line.strip_prefix("#EXT-X-MEDIA-SEQUENCE:") {
            media_sequence = v
                .trim()
                .parse()
                .map_err(|_| AppError::invalid_request("invalid EXT-X-MEDIA-SEQUENCE"))?;
        } else if let Some(v) = line.strip_prefix("#EXT-X-DISCONTINUITY-SEQUENCE:") {
            discontinuity_sequence = v
                .trim()
                .parse()
                .map_err(|_| AppError::invalid_request("invalid EXT-X-DISCONTINUITY-SEQUENCE"))?;
        } else if line == "#EXT-X-ENDLIST" {
            endlist = true;
        } else if let Some(v) = line.strip_prefix("#EXT-X-PLAYLIST-TYPE:") {
            playlist_type = Some(v.trim().to_string());
        } else if line == "#EXT-X-DISCONTINUITY" {
            pending_discontinuity = true;
        } else if let Some(v) = line.strip_prefix("#EXT-X-KEY:") {
            let attrs = parse_attributes(v);
            let method = attrs.get("METHOD").map(String::as_str).unwrap_or("NONE");
            if method != "NONE" {
                encrypted = true;
            }
        } else if let Some(v) = line.strip_prefix("#EXT-X-MAP:") {
            let attrs = parse_attributes(v);
            let uri_text = attrs
                .get("URI")
                .ok_or_else(|| AppError::invalid_request("EXT-X-MAP without URI"))?;
            let uri = resolve_uri(base_url, uri_text)?;
            let byte_range = match attrs.get("BYTERANGE") {
                Some(spec) => {
                    let parsed = parse_byte_range_spec(spec, "EXT-X-MAP")?;
                    let offset = parsed.offset.ok_or_else(|| {
                        AppError::invalid_request("EXT-X-MAP byte range needs an explicit offset")
                    })?;
                    Some(ResolvedByteRange {
                        offset,
                        length: parsed.length,
                    })
                }
                None => None,
            };
            current_map = Some(InitSection { uri, byte_range });
        } else if let Some(v) = line.strip_prefix("#EXTINF:") {
            let (duration_text, title) = match v.split_once(',') {
                Some((d, t)) => (d, Some(t.to_string())),
                None => (v, None),
            };
            let duration_us = parse_extinf_duration_us(duration_text, "media playlist")?;
            pending_duration = Some((duration_us, title));
        } else if let Some(v) = line.strip_prefix("#EXT-X-BYTERANGE:") {
            pending_byte_range = Some(parse_byte_range_spec(v, "media segment")?);
        } else if line.starts_with('#') {
            // Unknown or informational tag.
        } else {
            let (duration_us, title) = pending_duration.take().ok_or_else(|| {
                AppError::invalid_request("segment URI without a preceding EXTINF tag")
            })?;
            if duration_us == 0 {
                return Err(AppError::timeline("segment has zero EXTINF duration"));
            }
            let uri = resolve_uri(base_url, line)?;
            let index = segments.len() as u64;
            let sequence = media_sequence
                .checked_add(index)
                .ok_or_else(|| AppError::invalid_request("media sequence overflow"))?;
            let byte_range = match pending_byte_range.take() {
                Some(br) => {
                    let offset = match br.offset {
                        Some(offset) => offset,
                        None => *previous_range_end.get(&uri).ok_or_else(|| {
                            AppError::invalid_request(
                                "byte range without offset has no preceding sub-range for the same URI",
                            )
                        })?,
                    };
                    let end = offset
                        .checked_add(br.length)
                        .ok_or_else(|| AppError::invalid_request("byte range overflow"))?;
                    previous_range_end.insert(uri.clone(), end);
                    Some(ResolvedByteRange {
                        offset,
                        length: br.length,
                    })
                }
                None => None,
            };
            segments.push(MediaSegment {
                uri,
                duration_us,
                sequence,
                byte_range,
                discontinuity: pending_discontinuity,
                map: current_map.clone(),
                title,
            });
            pending_discontinuity = false;
        }
    }
    if encrypted {
        return Err(AppError::encryption());
    }
    if segments.is_empty() {
        return Err(AppError::invalid_request("media playlist has no segments"));
    }
    if !endlist {
        return Err(AppError::live_playlist());
    }
    Ok(MediaPlaylist {
        version,
        target_duration_us,
        media_sequence,
        discontinuity_sequence,
        endlist,
        playlist_type,
        segments,
        base_url: base_url.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str = "http://127.0.0.1:8787/vod/media.m3u8";

    #[test]
    fn parses_durations_exactly() {
        assert_eq!(parse_extinf_duration_us("6", "t").unwrap(), 6_000_000);
        assert_eq!(parse_extinf_duration_us("6.006", "t").unwrap(), 6_006_000);
        assert_eq!(parse_extinf_duration_us("0.0000005", "t").unwrap(), 1);
        assert_eq!(
            parse_extinf_duration_us("7.123456499", "t").unwrap(),
            7_123_456
        );
        assert!(parse_extinf_duration_us("-1", "t").is_err());
        assert!(parse_extinf_duration_us("abc", "t").is_err());
    }

    #[test]
    fn parses_master_with_audio() {
        let text = "#EXTM3U\n\
            #EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"aud\",NAME=\"en\",DEFAULT=YES,URI=\"audio.m3u8\"\n\
            #EXT-X-STREAM-INF:BANDWIDTH=800000,RESOLUTION=640x360,AUDIO=\"aud\"\n\
            low/index.m3u8\n\
            #EXT-X-STREAM-INF:BANDWIDTH=2500000,RESOLUTION=1280x720,AUDIO=\"aud\"\n\
            high/index.m3u8\n";
        let master = parse_master_playlist(text.as_bytes(), BASE).unwrap();
        assert_eq!(master.variants.len(), 2);
        assert_eq!(master.variants[1].bandwidth, 2_500_000);
        assert_eq!(
            master.variants[1].uri,
            "http://127.0.0.1:8787/vod/high/index.m3u8"
        );
        assert_eq!(master.audio_renditions.len(), 1);
        assert_eq!(
            master.audio_renditions[0].uri.as_deref(),
            Some("http://127.0.0.1:8787/vod/audio.m3u8")
        );
    }

    #[test]
    fn parses_media_with_sequence_map_range_discontinuity() {
        let text = "#EXTM3U\n\
            #EXT-X-VERSION:7\n\
            #EXT-X-TARGETDURATION:6\n\
            #EXT-X-MEDIA-SEQUENCE:100\n\
            #EXT-X-DISCONTINUITY-SEQUENCE:2\n\
            #EXT-X-MAP:URI=\"init.mp4\",BYTERANGE=\"720@0\"\n\
            #EXTINF:6.0,\n\
            #EXT-X-BYTERANGE:1000@720\n\
            seg.mp4\n\
            #EXT-X-DISCONTINUITY\n\
            #EXTINF:2.5,\n\
            other.mp4\n\
            #EXTINF:1.0,\n\
            seg.mp4\n\
            #EXT-X-ENDLIST\n";
        let media = parse_media_playlist(text.as_bytes(), BASE).unwrap();
        assert_eq!(media.media_sequence, 100);
        assert_eq!(media.discontinuity_sequence, 2);
        assert!(media.endlist);
        assert_eq!(media.segments.len(), 3);
        assert_eq!(media.segments[0].sequence, 100);
        assert_eq!(media.segments[1].sequence, 101);
        assert_eq!(
            media.segments[0].byte_range,
            Some(ResolvedByteRange {
                offset: 720,
                length: 1000
            })
        );
        assert_eq!(
            media.segments[0].map,
            Some(InitSection {
                uri: "http://127.0.0.1:8787/vod/init.mp4".to_string(),
                byte_range: Some(ResolvedByteRange {
                    offset: 0,
                    length: 720
                }),
            })
        );
        assert!(media.segments[1].discontinuity);
        assert_eq!(media.segments[2].duration_us, 1_000_000);
    }

    #[test]
    fn rejects_live_and_encrypted() {
        let live = "#EXTM3U\n#EXTINF:6,\na.ts\n";
        assert_eq!(
            parse_media_playlist(live.as_bytes(), BASE)
                .unwrap_err()
                .code,
            "live_playlist"
        );
        let encrypted =
            "#EXTM3U\n#EXT-X-KEY:METHOD=AES-128,URI=\"k\"\n#EXTINF:6,\na.ts\n#EXT-X-ENDLIST\n";
        assert_eq!(
            parse_media_playlist(encrypted.as_bytes(), BASE)
                .unwrap_err()
                .code,
            "encrypted_source"
        );
    }
}
