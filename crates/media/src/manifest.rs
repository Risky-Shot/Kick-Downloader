//! Local HLS manifest writer. Every URI points to an owned local file and
//! remote byte offsets are removed because resources are stored separately.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use kickdl_core::{AppError, Result};
use kickdl_hls::{Plan, RangePlan, TrackKind};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManifestSet {
    pub range_id: String,
    pub track: TrackKind,
    pub path: PathBuf,
    pub segment_count: usize,
}

fn sanitize(input: &str) -> String {
    let out: String = input
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if out.is_empty() {
        "range".to_string()
    } else {
        out
    }
}

fn write_track_manifest(
    plan: &Plan,
    range: &RangePlan,
    track_kind: TrackKind,
    manifests_dir: &Path,
    resource_map: &HashMap<String, String>,
) -> Result<ManifestSet> {
    let range_track = range
        .tracks
        .iter()
        .find(|t| t.track == track_kind)
        .ok_or_else(|| AppError::media("planned range has no matching track"))?;
    let filename = format!(
        "range-{}-{}.m3u8",
        sanitize(&range.range.id),
        track_kind.as_str()
    );
    let path = manifests_dir.join(filename);
    let mut text = String::new();
    text.push_str("#EXTM3U\n#EXT-X-VERSION:7\n#EXT-X-PLAYLIST-TYPE:VOD\n");
    let max_duration_us = range_track
        .segments
        .iter()
        .map(|s| s.duration_us)
        .max()
        .unwrap_or(0);
    let target_secs = max_duration_us.div_ceil(1_000_000).max(1);
    text.push_str(&format!("#EXT-X-TARGETDURATION:{target_secs}\n"));
    if let Some(first) = range_track.segments.first() {
        text.push_str(&format!("#EXT-X-MEDIA-SEQUENCE:{}\n", first.sequence));
    }
    let mut current_init: Option<String> = None;
    for (index, segment) in range_track.segments.iter().enumerate() {
        if index > 0 && segment.discontinuity {
            text.push_str("#EXT-X-DISCONTINUITY\n");
        }
        if let Some(init_key) = &segment.init_key {
            let init_cache = init_key.cache_key();
            if current_init.as_deref() != Some(init_cache.as_str()) {
                let rel = resource_map.get(&init_cache).ok_or_else(|| {
                    AppError::media("initialization resource is missing from the cache map")
                })?;
                text.push_str(&format!("#EXT-X-MAP:URI=\"{}\"\n", format_uri(rel)));
                current_init = Some(init_cache);
            }
        }
        let seg_cache = segment.key.cache_key();
        let rel = resource_map
            .get(&seg_cache)
            .ok_or_else(|| AppError::media("segment resource is missing from the cache map"))?;
        text.push_str(&format!(
            "#EXTINF:{}.{:06},\n{}\n",
            segment.duration_us / 1_000_000,
            segment.duration_us % 1_000_000,
            format_uri(rel)
        ));
    }
    text.push_str("#EXT-X-ENDLIST\n");
    let _ = plan;
    std::fs::write(&path, text)
        .map_err(|e| AppError::filesystem(format!("cannot write local manifest: {e}")))?;
    Ok(ManifestSet {
        range_id: range.range.id.clone(),
        track: track_kind,
        path,
        segment_count: range_track.segments.len(),
    })
}

fn format_uri(relative_path: &str) -> String {
    format!("../{}", relative_path.replace('\\', "/"))
}

/// Write one local playlist per range and track, in playlist order, with all
/// URIs rewritten to owned local files.
pub fn write_local_manifests(
    plan: &Plan,
    manifests_dir: &Path,
    resource_map: &HashMap<String, String>,
) -> Result<Vec<ManifestSet>> {
    std::fs::create_dir_all(manifests_dir)
        .map_err(|e| AppError::filesystem(format!("cannot create manifest folder: {e}")))?;
    let mut out = Vec::new();
    for range in &plan.ranges {
        for track in &range.tracks {
            out.push(write_track_manifest(
                plan,
                range,
                track.track,
                manifests_dir,
                resource_map,
            )?);
        }
    }
    Ok(out)
}
