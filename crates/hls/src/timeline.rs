//! Cumulative presentation timelines. Segment offsets use checked EXTINF
//! sums, never target duration.

use kickdl_core::{AppError, Result};
use serde::{Deserialize, Serialize};

use crate::parser::{InitSection, MediaPlaylist, ResolvedByteRange};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrackKind {
    Video,
    Audio,
}

impl TrackKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            TrackKind::Video => "video",
            TrackKind::Audio => "audio",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackSegment {
    /// Zero-based playlist index.
    pub index: usize,
    /// HLS media sequence number. Kept separate from user-facing ordinals.
    pub sequence: u64,
    /// Discontinuity epoch (discontinuity sequence plus local increments).
    pub epoch: u64,
    pub start_us: u64,
    pub end_us: u64,
    pub duration_us: u64,
    /// Absolute media URI. Keep in memory only.
    pub uri: String,
    pub byte_range: Option<ResolvedByteRange>,
    pub init: Option<InitSection>,
    pub discontinuity: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Track {
    pub kind: TrackKind,
    pub media_sequence: u64,
    pub segments: Vec<TrackSegment>,
    pub duration_us: u64,
}

/// Build a cumulative presentation timeline with checked arithmetic.
pub fn build_track(playlist: &MediaPlaylist, kind: TrackKind) -> Result<Track> {
    let mut segments = Vec::with_capacity(playlist.segments.len());
    let mut cursor = 0u64;
    let mut epoch = playlist.discontinuity_sequence;
    for (index, segment) in playlist.segments.iter().enumerate() {
        if segment.discontinuity && index > 0 {
            epoch = epoch
                .checked_add(1)
                .ok_or_else(|| AppError::timeline("discontinuity sequence overflow"))?;
        }
        let start_us = cursor;
        let end_us = start_us
            .checked_add(segment.duration_us)
            .ok_or_else(|| AppError::timeline("timeline duration overflow"))?;
        segments.push(TrackSegment {
            index,
            sequence: segment.sequence,
            epoch,
            start_us,
            end_us,
            duration_us: segment.duration_us,
            uri: segment.uri.clone(),
            byte_range: segment.byte_range.clone(),
            init: segment.map.clone(),
            discontinuity: segment.discontinuity,
        });
        cursor = end_us;
    }
    Ok(Track {
        kind,
        media_sequence: playlist.media_sequence,
        segments,
        duration_us: cursor,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::parse_media_playlist;

    #[test]
    fn cumulative_rounding_uses_extinf_values() {
        let text = "#EXTM3U\n#EXT-X-MEDIA-SEQUENCE:50\n\
            #EXTINF:6.006,\na.ts\n\
            #EXTINF:5.994,\nb.ts\n\
            #EXTINF:7.125,\nc.ts\n\
            #EXT-X-ENDLIST\n";
        let playlist = parse_media_playlist(text.as_bytes(), "http://127.0.0.1/p.m3u8").unwrap();
        let track = build_track(&playlist, TrackKind::Video).unwrap();
        assert_eq!(track.segments[0].sequence, 50);
        assert_eq!(track.segments[0].start_us, 0);
        assert_eq!(track.segments[0].end_us, 6_006_000);
        assert_eq!(track.segments[1].start_us, 6_006_000);
        assert_eq!(track.segments[1].end_us, 12_000_000);
        assert_eq!(track.segments[2].end_us, 19_125_000);
        assert_eq!(track.duration_us, 19_125_000);
    }
}
