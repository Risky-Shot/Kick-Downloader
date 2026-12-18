//! Pure range planner: validation, per-range selection, transport
//! deduplication and recorded decode dependencies.

use std::collections::{HashMap, HashSet};

use kickdl_core::{redact_url, AppError, Result, TimeRange};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::parser::{InitSection, MasterPlaylist, ResolvedByteRange};
use crate::timeline::{Track, TrackKind, TrackSegment};

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ResourceKey {
    pub track: TrackKind,
    pub init: bool,
    pub epoch: u64,
    pub sequence: u64,
    pub byte_range: Option<ResolvedByteRange>,
    /// Redacted URI identity (no query, fragment or user info).
    pub uri_identity: String,
}

impl ResourceKey {
    pub fn cache_key(&self) -> String {
        let mut hasher = Sha256::new();
        hasher.update(self.track.as_str().as_bytes());
        hasher.update([u8::from(self.init)]);
        hasher.update(self.epoch.to_le_bytes());
        hasher.update(self.sequence.to_le_bytes());
        match &self.byte_range {
            Some(r) => {
                hasher.update([1u8]);
                hasher.update(r.offset.to_le_bytes());
                hasher.update(r.length.to_le_bytes());
            }
            None => hasher.update([0u8]),
        }
        hasher.update(self.uri_identity.as_bytes());
        hex::encode(hasher.finalize())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlannedResource {
    pub key: ResourceKey,
    /// Full URI, kept in memory only. Never write this into logs or reports.
    #[serde(skip)]
    pub uri: String,
    pub init: bool,
    pub epoch: u64,
    pub sequence: u64,
    pub byte_range: Option<ResolvedByteRange>,
    pub duration_us: u64,
    pub estimated_bytes: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlannedSegment {
    pub index: usize,
    pub sequence: u64,
    pub epoch: u64,
    pub start_us: u64,
    pub end_us: u64,
    pub duration_us: u64,
    #[serde(skip)]
    pub uri: String,
    pub key: ResourceKey,
    pub init_key: Option<ResourceKey>,
    pub discontinuity: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RangeTrackPlan {
    pub track: TrackKind,
    pub segments: Vec<PlannedSegment>,
    pub first_start_us: u64,
    pub last_end_us: u64,
    pub front_trim_us: u64,
    pub tail_trim_us: u64,
    pub selection_duration_us: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RangePlan {
    pub range: TimeRange,
    pub tracks: Vec<RangeTrackPlan>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DependencyRecord {
    pub range_id: String,
    pub track: TrackKind,
    pub requested_segment_index: usize,
    pub added_sequences: Vec<u64>,
    pub reason: String,
    pub resolved: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Plan {
    pub source_identity: String,
    pub source_version: String,
    pub quality: String,
    pub rendition: String,
    pub audio_rendition: Option<String>,
    pub full: bool,
    pub tracks: Vec<Track>,
    pub ranges: Vec<RangePlan>,
    pub resources: Vec<PlannedResource>,
    pub nominal_duration_us: u64,
    pub unique_transfer_duration_us: u64,
    pub estimated_bytes: Option<u64>,
    pub unresolved_pre_roll: Vec<String>,
    pub dependencies: Vec<DependencyRecord>,
    pub warnings: Vec<String>,
    pub allow_predecessors: bool,
    pub max_predecessors: usize,
}

#[derive(Debug, Clone)]
pub struct SelectedVariant {
    pub variant: crate::parser::MasterVariant,
    pub audio: Option<crate::parser::AudioRendition>,
}

/// Select a rendition from a master playlist. `quality` accepts `best`,
/// `worst`, a height such as `720p`, or a one-based variant ordinal `#2`.
pub fn select_variant(master: &MasterPlaylist, quality: &str) -> Result<SelectedVariant> {
    let trimmed = quality.trim();
    let lower = trimmed.to_ascii_lowercase();
    let chosen = if lower == "best" || lower.is_empty() {
        master
            .variants
            .iter()
            .max_by_key(|v| {
                let (w, h) = v.resolution.unwrap_or((0, 0));
                (h, w, v.bandwidth)
            })
            .cloned()
    } else if lower == "worst" {
        master
            .variants
            .iter()
            .min_by_key(|v| {
                let (w, h) = v.resolution.unwrap_or((0, 0));
                (h, w, v.bandwidth)
            })
            .cloned()
    } else if let Some(index_text) = trimmed.strip_prefix('#') {
        let ordinal: usize = index_text.parse().map_err(|_| {
            AppError::invalid_request(format!("invalid quality ordinal '{quality}'"))
        })?;
        if ordinal == 0 || ordinal > master.variants.len() {
            return Err(AppError::invalid_request(format!(
                "quality ordinal {ordinal} is out of range (1..={})",
                master.variants.len()
            )));
        }
        Some(master.variants[ordinal - 1].clone())
    } else if let Some(height_text) = lower.strip_suffix('p') {
        let height: u32 = height_text
            .parse()
            .map_err(|_| AppError::invalid_request(format!("invalid quality '{quality}'")))?;
        master
            .variants
            .iter()
            .filter(|v| v.resolution.map(|(_, h)| h) == Some(height))
            .max_by_key(|v| v.bandwidth)
            .cloned()
    } else if let Ok(height) = lower.parse::<u32>() {
        // Accept a bare height such as "720" as well as "720p".
        master
            .variants
            .iter()
            .filter(|v| v.resolution.map(|(_, h)| h) == Some(height))
            .max_by_key(|v| v.bandwidth)
            .cloned()
    } else {
        return Err(AppError::invalid_request(format!(
            "unknown quality '{quality}'; use best, worst, a height like 720p, or #N"
        )));
    };
    let variant = chosen.ok_or_else(|| {
        let available: Vec<String> = master
            .variants
            .iter()
            .filter_map(|v| v.resolution.map(|(_, h)| format!("{h}p")))
            .collect();
        AppError::invalid_request(format!(
            "no rendition matches quality '{quality}'; available: {}",
            if available.is_empty() {
                "unknown".to_string()
            } else {
                available.join(", ")
            }
        ))
    })?;
    let audio = variant.audio_group.as_ref().and_then(|group| {
        let candidates: Vec<_> = master
            .audio_renditions
            .iter()
            .filter(|a| &a.group_id == group && a.uri.is_some())
            .collect();
        candidates
            .iter()
            .find(|a| a.default)
            .or_else(|| candidates.iter().find(|a| a.autoselect))
            .or_else(|| candidates.first())
            .map(|a| (*a).clone())
    });
    Ok(SelectedVariant { variant, audio })
}

/// Validate range list against the specification contract.
pub fn validate_ranges(ranges: &[TimeRange], duration_us: u64, full: bool) -> Result<()> {
    if full {
        if !ranges.is_empty() {
            return Err(AppError::invalid_request(
                "full download and explicit ranges cannot both be set",
            ));
        }
        return Ok(());
    }
    if ranges.is_empty() {
        return Err(AppError::invalid_request(
            "set full=true or give at least one range",
        ));
    }
    let mut seen = HashSet::new();
    for range in ranges {
        if range.id.trim().is_empty() {
            return Err(AppError::invalid_range("range id must not be empty"));
        }
        if !seen.insert(range.id.clone()) {
            return Err(AppError::duplicate_range_id(&range.id));
        }
        if range.start_us >= range.end_us {
            return Err(AppError::invalid_range(format!(
                "range '{}' must have start < end",
                range.id
            )));
        }
        if range.end_us > duration_us {
            return Err(AppError::invalid_range(format!(
                "range '{}' ends after the available duration",
                range.id
            )));
        }
    }
    Ok(())
}

fn segment_key(track: TrackKind, segment: &TrackSegment) -> ResourceKey {
    ResourceKey {
        track,
        init: false,
        epoch: segment.epoch,
        sequence: segment.sequence,
        byte_range: segment.byte_range.clone(),
        uri_identity: redact_url(&segment.uri),
    }
}

fn init_key(track: TrackKind, init: &InitSection) -> ResourceKey {
    ResourceKey {
        track,
        init: true,
        epoch: 0,
        sequence: 0,
        byte_range: init.byte_range.clone(),
        uri_identity: redact_url(&init.uri),
    }
}

fn init_resource(track: TrackKind, init: &InitSection) -> PlannedResource {
    let key = init_key(track, init);
    PlannedResource {
        key,
        uri: init.uri.clone(),
        init: true,
        epoch: 0,
        sequence: 0,
        byte_range: init.byte_range.clone(),
        duration_us: 0,
        estimated_bytes: init.byte_range.as_ref().map(|r| r.length),
    }
}

fn select_track(
    track: &Track,
    range: &TimeRange,
    allow_predecessors: bool,
    dependencies: &mut Vec<DependencyRecord>,
    range_index: usize,
) -> Result<RangeTrackPlan> {
    let selected: Vec<&TrackSegment> = track
        .segments
        .iter()
        .filter(|seg| seg.start_us < range.end_us && seg.end_us > range.start_us)
        .collect();
    if selected.is_empty() {
        return Err(AppError::timeline(format!(
            "range '{}' selects no {} segments",
            range.id,
            track.kind.as_str()
        )));
    }
    let first_start = selected[0].start_us;
    let last_end = selected[selected.len() - 1].end_us;
    if range.start_us < first_start || range.end_us > last_end {
        return Err(AppError::timeline(format!(
            "range '{}' is outside the {} timeline",
            range.id,
            track.kind.as_str()
        )));
    }

    let segments: Vec<PlannedSegment> = selected
        .iter()
        .map(|seg| PlannedSegment {
            index: seg.index,
            sequence: seg.sequence,
            epoch: seg.epoch,
            start_us: seg.start_us,
            end_us: seg.end_us,
            duration_us: seg.duration_us,
            uri: seg.uri.clone(),
            key: segment_key(track.kind, seg),
            init_key: seg.init.as_ref().map(|init| init_key(track.kind, init)),
            discontinuity: seg.discontinuity,
        })
        .collect();
    let front_trim_us = range.start_us.saturating_sub(first_start);
    let tail_trim_us = last_end.saturating_sub(range.end_us);
    let selection_duration_us = last_end.saturating_sub(first_start);

    // Record the status of the default dependency policy without fetching
    // anything during planning. Actual predecessor extension happens only
    // after local media inspection.
    if allow_predecessors {
        let first = selected[0];
        let needed_for_cut = first.start_us < range.start_us;
        let _ = needed_for_cut;
        dependencies.push(DependencyRecord {
            range_id: range.id.clone(),
            track: track.kind,
            requested_segment_index: first.index,
            added_sequences: Vec::new(),
            reason: format!(
                "range {} starts at {} us; selected {} segment(s) beginning at {} us; predecessor search deferred to local media inspection",
                range.id, range.start_us, selected.len(), first.start_us
            ),
            resolved: true,
        });
        let _ = range_index;
    }

    Ok(RangeTrackPlan {
        track: track.kind,
        segments,
        first_start_us: first_start,
        last_end_us: last_end,
        front_trim_us,
        tail_trim_us,
        selection_duration_us,
    })
}

fn collect_resources(
    tracks: &[Track],
    ranges: &[RangePlan],
    source_identity: &str,
) -> Result<Vec<PlannedResource>> {
    let mut resources = Vec::new();
    let mut seen: HashMap<ResourceKey, usize> = HashMap::new();
    for range in ranges {
        for range_track in &range.tracks {
            let global_track = tracks
                .iter()
                .find(|t| t.kind == range_track.track)
                .ok_or_else(|| AppError::internal("planned track missing from timeline"))?;
            for segment in &range_track.segments {
                let global = global_track
                    .segments
                    .get(segment.index)
                    .ok_or_else(|| AppError::internal("planned segment missing from timeline"))?;
                if let Some(init) = &global.init {
                    let key = init_key(global_track.kind, init);
                    if !seen.contains_key(&key) {
                        seen.insert(key.clone(), resources.len());
                        resources.push(init_resource(global_track.kind, init));
                    }
                }
                let key = segment_key(global_track.kind, global);
                if !seen.contains_key(&key) {
                    seen.insert(key.clone(), resources.len());
                    resources.push(PlannedResource {
                        key,
                        uri: global.uri.clone(),
                        init: false,
                        epoch: global.epoch,
                        sequence: global.sequence,
                        byte_range: global.byte_range.clone(),
                        duration_us: global.duration_us,
                        estimated_bytes: global.byte_range.as_ref().map(|r| r.length),
                    });
                }
            }
        }
    }
    let _ = source_identity;
    Ok(resources)
}

fn timeline_fingerprint(source_identity: &str, tracks: &[Track]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(source_identity.as_bytes());
    for track in tracks {
        hasher.update(track.kind.as_str().as_bytes());
        hasher.update(track.media_sequence.to_le_bytes());
        hasher.update(track.duration_us.to_le_bytes());
        for seg in &track.segments {
            hasher.update(seg.sequence.to_le_bytes());
            hasher.update(seg.epoch.to_le_bytes());
            hasher.update(seg.start_us.to_le_bytes());
            hasher.update(seg.duration_us.to_le_bytes());
            hasher.update(redact_url(&seg.uri).as_bytes());
            match &seg.byte_range {
                Some(r) => {
                    hasher.update([1u8]);
                    hasher.update(r.offset.to_le_bytes());
                    hasher.update(r.length.to_le_bytes());
                }
                None => hasher.update([0u8]),
            }
            if let Some(init) = &seg.init {
                hasher.update(redact_url(&init.uri).as_bytes());
                if let Some(r) = &init.byte_range {
                    hasher.update(r.offset.to_le_bytes());
                    hasher.update(r.length.to_le_bytes());
                }
            }
        }
    }
    hex::encode(hasher.finalize())
}

pub struct PlanInputs<'a> {
    pub source_identity: String,
    pub quality: String,
    pub rendition: String,
    pub audio_rendition: Option<String>,
    pub video: &'a Track,
    pub audio: Option<&'a Track>,
    pub full: bool,
    pub ranges: &'a [TimeRange],
    pub allow_predecessors: bool,
    pub max_predecessors: usize,
}

/// Build a complete plan before any media I/O.
pub fn build_plan(inputs: PlanInputs<'_>) -> Result<Plan> {
    let video = inputs.video;
    let mut tracks = vec![video.clone()];
    if let Some(audio) = inputs.audio {
        reconcile_timelines(video, audio)?;
        tracks.push(audio.clone());
    }
    let duration_us = video.duration_us;
    if duration_us == 0 {
        return Err(AppError::timeline("source has zero duration"));
    }
    validate_ranges(inputs.ranges, duration_us, inputs.full)?;

    let range_list: Vec<TimeRange> = if inputs.full {
        vec![TimeRange {
            id: "full".to_string(),
            start_us: 0,
            end_us: duration_us,
        }]
    } else {
        inputs.ranges.to_vec()
    };

    let mut dependencies = Vec::new();
    let mut range_plans = Vec::new();
    for (range_index, range) in range_list.iter().enumerate() {
        let mut track_plans = Vec::new();
        for track in &tracks {
            if range.end_us > track.duration_us {
                return Err(AppError::timeline(format!(
                    "range '{}' ends at {} us but the {} track ends at {} us",
                    range.id,
                    range.end_us,
                    track.kind.as_str(),
                    track.duration_us
                )));
            }
            let plan = select_track(
                track,
                range,
                inputs.allow_predecessors,
                &mut dependencies,
                range_index,
            )?;
            track_plans.push(plan);
        }
        range_plans.push(RangePlan {
            range: range.clone(),
            tracks: track_plans,
        });
    }

    let resources = collect_resources(&tracks, &range_plans, &inputs.source_identity)?;
    let nominal_duration_us = range_list.iter().try_fold(0u64, |acc, r| {
        acc.checked_add(r.duration_us())
            .ok_or_else(|| AppError::timeline("nominal duration overflow"))
    })?;
    let unique_transfer_duration_us =
        resources
            .iter()
            .filter(|r| !r.init)
            .try_fold(0u64, |acc, r| {
                acc.checked_add(r.duration_us)
                    .ok_or_else(|| AppError::timeline("transfer duration overflow"))
            })?;
    let estimated_bytes = if resources.iter().all(|r| r.estimated_bytes.is_some()) {
        resources.iter().try_fold(0u64, |acc, r| {
            acc.checked_add(r.estimated_bytes.unwrap_or(0))
        })
    } else {
        None
    };
    let source_version = timeline_fingerprint(&inputs.source_identity, &tracks);

    Ok(Plan {
        source_identity: inputs.source_identity,
        source_version,
        quality: inputs.quality,
        rendition: inputs.rendition,
        audio_rendition: inputs.audio_rendition,
        full: inputs.full,
        tracks,
        ranges: range_plans,
        resources,
        nominal_duration_us,
        unique_transfer_duration_us,
        estimated_bytes,
        unresolved_pre_roll: Vec::new(),
        dependencies,
        warnings: Vec::new(),
        allow_predecessors: inputs.allow_predecessors,
        max_predecessors: inputs.max_predecessors,
    })
}

fn reconcile_timelines(video: &Track, audio: &Track) -> Result<()> {
    let video_last = video.segments.last().map(|s| s.duration_us).unwrap_or(0);
    let audio_last = audio.segments.last().map(|s| s.duration_us).unwrap_or(0);
    let tolerance = video_last.max(audio_last);
    let diff = video.duration_us.abs_diff(audio.duration_us);
    if diff > tolerance {
        return Err(AppError::timeline(format!(
            "audio duration {} us and video duration {} us cannot be reconciled",
            audio.duration_us, video.duration_us
        )));
    }
    let video_start = video.segments.first().map(|s| s.start_us).unwrap_or(0);
    let audio_start = audio.segments.first().map(|s| s.start_us).unwrap_or(0);
    if video_start != 0 || audio_start != 0 {
        return Err(AppError::timeline(
            "tracks must share a common presentation timeline starting at zero",
        ));
    }
    Ok(())
}

/// Decide whether the first selected media segment starts at a decodable
/// boundary. The implementation (media probe or test double) inspects local
/// files only.
pub trait SegmentProbe {
    fn is_decodable_start(
        &self,
        range_index: usize,
        track: TrackKind,
        segment: &PlannedSegment,
    ) -> Result<bool>;
}

/// Extend each range backwards to a decodable start within the same epoch.
/// Searches at most `plan.max_predecessors` segments and records every reason.
pub fn resolve_decode_dependencies(plan: &mut Plan, probe: &dyn SegmentProbe) -> Result<()> {
    if !plan.allow_predecessors {
        return Ok(());
    }
    let max = plan.max_predecessors;
    let tracks = plan.tracks.clone();
    let mut new_records = Vec::new();
    for (range_index, range_plan) in plan.ranges.iter_mut().enumerate() {
        for track_plan in &mut range_plan.tracks {
            let global_track = tracks
                .iter()
                .find(|t| t.kind == track_plan.track)
                .ok_or_else(|| AppError::internal("track missing during dependency check"))?;
            loop {
                let first = track_plan
                    .segments
                    .first()
                    .cloned()
                    .ok_or_else(|| AppError::timeline("empty track selection"))?;
                if probe.is_decodable_start(range_index, track_plan.track, &first)? {
                    break;
                }
                let added_count = track_plan
                    .segments
                    .iter()
                    .filter(|s| s.index < first.index && s.sequence != first.sequence)
                    .count();
                if added_count >= max {
                    return Err(AppError::media(format!(
                        "range '{}' {} track does not start at a decodable boundary after {} predecessor segments in epoch {}",
                        range_plan.range.id, track_plan.track.as_str(), max, first.epoch
                    )));
                }
                let previous_index = first.index.checked_sub(1).ok_or_else(|| {
                    AppError::media(format!(
                        "range '{}' {} track starts at the first playlist segment and is not decodable",
                        range_plan.range.id,
                        track_plan.track.as_str()
                    ))
                })?;
                let previous = global_track
                    .segments
                    .get(previous_index)
                    .ok_or_else(|| AppError::internal("predecessor index missing from timeline"))?;
                if previous.epoch != first.epoch {
                    return Err(AppError::media(format!(
                        "range '{}' {} track does not start at a decodable boundary and no predecessor exists in epoch {}",
                        range_plan.range.id,
                        track_plan.track.as_str(),
                        first.epoch
                    )));
                }
                let prev_planned = PlannedSegment {
                    index: previous.index,
                    sequence: previous.sequence,
                    epoch: previous.epoch,
                    start_us: previous.start_us,
                    end_us: previous.end_us,
                    duration_us: previous.duration_us,
                    uri: previous.uri.clone(),
                    key: segment_key(global_track.kind, previous),
                    init_key: previous
                        .init
                        .as_ref()
                        .map(|init| init_key(global_track.kind, init)),
                    discontinuity: previous.discontinuity,
                };
                new_records.push(DependencyRecord {
                    range_id: range_plan.range.id.clone(),
                    track: track_plan.track,
                    requested_segment_index: previous.index,
                    added_sequences: vec![previous.sequence],
                    reason: format!(
                        "first selected segment {} did not start at a decodable boundary; added predecessor sequence {} within epoch {}",
                        first.sequence, previous.sequence, previous.epoch
                    ),
                    resolved: true,
                });
                track_plan.segments.insert(0, prev_planned);
                track_plan.first_start_us = previous.start_us;
                track_plan.front_trim_us =
                    range_plan.range.start_us.saturating_sub(previous.start_us);
                track_plan.selection_duration_us = track_plan
                    .last_end_us
                    .saturating_sub(track_plan.first_start_us);
            }
        }
    }
    if !new_records.is_empty() {
        plan.dependencies.extend(new_records);
        plan.resources = collect_resources(&tracks, &plan.ranges, &plan.source_identity)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::parse_media_playlist;
    use crate::timeline::build_track;
    use kickdl_core::parse_time_us;

    fn six_second_playlist(count: u64) -> Vec<u8> {
        let mut text = String::from("#EXTM3U\n#EXT-X-TARGETDURATION:6\n#EXT-X-MEDIA-SEQUENCE:1\n");
        for i in 1..=count {
            text.push_str(&format!("#EXTINF:6.0,\nseg-{i:04}.ts\n"));
        }
        text.push_str("#EXT-X-ENDLIST\n");
        text.into_bytes()
    }

    fn make_plan(bytes: &[u8], base: &str, ranges: &[TimeRange], full: bool) -> Plan {
        let playlist = parse_media_playlist(bytes, base).unwrap();
        let track = build_track(&playlist, TrackKind::Video).unwrap();
        build_plan(PlanInputs {
            source_identity: base.to_string(),
            quality: "best".to_string(),
            rendition: "fixture".to_string(),
            audio_rendition: None,
            video: &track,
            audio: None,
            full,
            ranges,
            allow_predecessors: true,
            max_predecessors: 3,
        })
        .unwrap()
    }

    #[test]
    fn s1_selects_900_segments_and_zero_forbidden() {
        let bytes = six_second_playlist(2400);
        let ranges = vec![
            TimeRange::new(
                "A",
                parse_time_us("01:00:00").unwrap(),
                parse_time_us("02:00:00").unwrap(),
            ),
            TimeRange::new(
                "B",
                parse_time_us("02:30:00").unwrap(),
                parse_time_us("03:00:00").unwrap(),
            ),
        ];
        let plan = make_plan(
            &bytes,
            "http://127.0.0.1:8787/vod/media.m3u8",
            &ranges,
            false,
        );
        assert_eq!(plan.resources.len(), 900);
        let first_range = &plan.ranges[0].tracks[0];
        assert_eq!(first_range.segments.first().unwrap().sequence, 601);
        assert_eq!(first_range.segments.last().unwrap().sequence, 1200);
        assert_eq!(first_range.front_trim_us, 0);
        assert_eq!(
            plan.ranges[1].tracks[0].segments.first().unwrap().sequence,
            1501
        );
        assert_eq!(
            plan.ranges[1].tracks[0].segments.last().unwrap().sequence,
            1800
        );
        assert_eq!(plan.nominal_duration_us, 5_400_000_000);
        assert_eq!(plan.unique_transfer_duration_us, 5_400_000_000);
        let forbidden: Vec<u64> = plan
            .resources
            .iter()
            .map(|r| r.sequence)
            .filter(|s| *s <= 600 || (1201..=1500).contains(s) || *s >= 1801)
            .collect();
        assert!(forbidden.is_empty(), "forbidden: {forbidden:?}");
    }

    #[test]
    fn s2_seven_second_timeline() {
        // 2057 segments of 7s plus a 1s final segment = 14400s.
        let mut text = String::from("#EXTM3U\n#EXT-X-TARGETDURATION:7\n#EXT-X-MEDIA-SEQUENCE:1\n");
        for _ in 0..2057 {
            text.push_str("#EXTINF:7.0,\nseg.ts\n");
        }
        text.push_str("#EXTINF:1.0,\nfinal.ts\n#EXT-X-ENDLIST\n");
        let ranges = vec![
            TimeRange::new("A", 3_600_000_000, 7_200_000_000),
            TimeRange::new("B", 9_000_000_000, 10_800_000_000),
        ];
        let plan = make_plan(
            text.as_bytes(),
            "http://127.0.0.1:8787/vod/media.m3u8",
            &ranges,
            false,
        );
        let a = &plan.ranges[0].tracks[0];
        let b = &plan.ranges[1].tracks[0];
        assert_eq!(a.segments.len(), 515);
        assert_eq!(b.segments.len(), 258);
        assert_eq!(plan.resources.len(), 773);
        assert_eq!(a.first_start_us, 3_598_000_000);
        assert_eq!(b.first_start_us, 8_995_000_000);
        assert_eq!(a.front_trim_us, 2_000_000);
        assert_eq!(b.front_trim_us, 5_000_000);
    }

    #[test]
    fn s3_trims_four_and_two_seconds() {
        let bytes = six_second_playlist(2400);
        let ranges = vec![TimeRange::new(
            "A",
            parse_time_us("01:00:04").unwrap(),
            parse_time_us("01:00:16").unwrap(),
        )];
        let plan = make_plan(
            &bytes,
            "http://127.0.0.1:8787/vod/media.m3u8",
            &ranges,
            false,
        );
        let selected = &plan.ranges[0].tracks[0];
        assert_eq!(selected.segments.len(), 3);
        assert_eq!(selected.segments[0].sequence, 601);
        assert_eq!(selected.segments[2].sequence, 603);
        assert_eq!(selected.front_trim_us, 4_000_000);
        assert_eq!(selected.tail_trim_us, 2_000_000);
    }

    #[test]
    fn s4_overlaps_dedupe_transport_but_keep_export_order() {
        let bytes = six_second_playlist(2400);
        let ranges = vec![
            TimeRange::new("A", 3_600_000_000, 7_200_000_000),
            TimeRange::new("B", 5_400_000_000, 9_000_000_000),
        ];
        let plan = make_plan(
            &bytes,
            "http://127.0.0.1:8787/vod/media.m3u8",
            &ranges,
            false,
        );
        assert_eq!(plan.resources.len(), 900);
        assert_eq!(plan.nominal_duration_us, 7_200_000_000);
        assert_eq!(plan.unique_transfer_duration_us, 5_400_000_000);
        assert_eq!(plan.unresolved_pre_roll.len(), 0);

        let reversed = vec![ranges[1].clone(), ranges[0].clone()];
        let plan_rev = make_plan(
            &bytes,
            "http://127.0.0.1:8787/vod/media.m3u8",
            &reversed,
            false,
        );
        assert_eq!(plan_rev.resources.len(), 900);
        // Preserve export order: reversed request changes resource order.
        assert_eq!(plan_rev.ranges[0].range.id, "B");
        assert_ne!(plan.resources[0].sequence, plan_rev.resources[0].sequence);
    }

    #[test]
    fn validates_ranges() {
        let bytes = six_second_playlist(10);
        let playlist = parse_media_playlist(&bytes, "http://127.0.0.1/p.m3u8").unwrap();
        let track = build_track(&playlist, TrackKind::Video).unwrap();
        let base = |ranges: &[TimeRange], full: bool| {
            build_plan(PlanInputs {
                source_identity: "x".into(),
                quality: "best".into(),
                rendition: "x".into(),
                audio_rendition: None,
                video: &track,
                audio: None,
                full,
                ranges,
                allow_predecessors: true,
                max_predecessors: 3,
            })
        };
        // empty
        assert!(base(&[], false).is_err());
        // reversed
        assert!(base(&[TimeRange::new("A", 6_000_000, 5_000_000)], false).is_err());
        // zero length
        assert!(base(&[TimeRange::new("A", 6_000_000, 6_000_000)], false).is_err());
        // out of bounds
        assert!(base(&[TimeRange::new("A", 0, 61_000_000)], false).is_err());
        // duplicate id
        assert_eq!(
            base(
                &[
                    TimeRange::new("A", 0, 6_000_000),
                    TimeRange::new("A", 6_000_000, 12_000_000)
                ],
                false
            )
            .unwrap_err()
            .code,
            "duplicate_range_id"
        );
        // adjacent valid
        assert!(base(
            &[
                TimeRange::new("A", 0, 6_000_000),
                TimeRange::new("B", 6_000_000, 12_000_000)
            ],
            false
        )
        .is_ok());
        // range ending exactly at EOF
        let plan_eof = base(&[TimeRange::new("A", 54_000_000, 60_000_000)], false).unwrap();
        assert_eq!(plan_eof.ranges[0].tracks[0].tail_trim_us, 0);
        // full with ranges rejected, full without ranges ok
        assert!(base(&[TimeRange::new("A", 0, 6_000_000)], true).is_err());
        let plan_full = base(&[], true).unwrap();
        assert_eq!(plan_full.resources.len(), 10);
    }

    #[test]
    fn fractional_durations_and_accurate_tail() {
        let text = "#EXTM3U\n#EXT-X-MEDIA-SEQUENCE:10\n\
            #EXTINF:1.5,\na.ts\n#EXTINF:1.5,\nb.ts\n#EXTINF:1.5,\nc.ts\n\
            #EXT-X-ENDLIST\n";
        let ranges = vec![TimeRange::new("A", 500_000, 3_000_000)];
        let plan = make_plan(text.as_bytes(), "http://127.0.0.1/v.m3u8", &ranges, false);
        let track_plan = &plan.ranges[0].tracks[0];
        assert_eq!(track_plan.segments.len(), 2);
        assert_eq!(track_plan.segments[0].sequence, 10);
        assert_eq!(track_plan.segments[1].sequence, 11);
        assert_eq!(track_plan.front_trim_us, 500_000);
        assert_eq!(track_plan.tail_trim_us, 0);
    }

    #[test]
    fn resolves_predecessors_and_records_reason() {
        let mut text =
            String::from("#EXTM3U\n#EXT-X-TARGETDURATION:6\n#EXT-X-MEDIA-SEQUENCE:100\n");
        for i in 0..10 {
            text.push_str(&format!("#EXTINF:6.0,\nseg-{i}.ts\n"));
        }
        text.push_str("#EXT-X-ENDLIST\n");
        let playlist = parse_media_playlist(text.as_bytes(), "http://127.0.0.1/v.m3u8").unwrap();
        let track = build_track(&playlist, TrackKind::Video).unwrap();
        let ranges = vec![TimeRange::new("A", 24_000_000, 30_000_000)];
        let mut plan = build_plan(PlanInputs {
            source_identity: "x".into(),
            quality: "best".into(),
            rendition: "x".into(),
            audio_rendition: None,
            video: &track,
            audio: None,
            full: false,
            ranges: &ranges,
            allow_predecessors: true,
            max_predecessors: 3,
        })
        .unwrap();
        assert_eq!(plan.resources.len(), 1);

        struct NeedsTwo;
        impl SegmentProbe for NeedsTwo {
            fn is_decodable_start(
                &self,
                _range: usize,
                _track: TrackKind,
                segment: &PlannedSegment,
            ) -> Result<bool> {
                Ok(segment.sequence <= 102)
            }
        }
        resolve_decode_dependencies(&mut plan, &NeedsTwo).unwrap();
        assert_eq!(plan.ranges[0].tracks[0].segments.len(), 3);
        assert_eq!(plan.ranges[0].tracks[0].segments[0].sequence, 102);
        assert_eq!(plan.resources.len(), 3);
        assert_eq!(
            plan.dependencies
                .iter()
                .filter(|d| !d.added_sequences.is_empty())
                .count(),
            2
        );
        assert!(plan
            .dependencies
            .iter()
            .any(|d| d.reason.contains("added predecessor sequence 102")));
    }

    #[test]
    fn predecessor_search_is_bounded_and_same_epoch() {
        let text = "#EXTM3U\n#EXT-X-TARGETDURATION:6\n#EXT-X-MEDIA-SEQUENCE:1\n\
            #EXTINF:6.0,\na.ts\n#EXTINF:6.0,\nb.ts\n#EXT-X-DISCONTINUITY\n\
            #EXTINF:6.0,\nc.ts\n#EXTINF:6.0,\nd.ts\n#EXT-X-ENDLIST\n";
        let playlist = parse_media_playlist(text.as_bytes(), "http://127.0.0.1/v.m3u8").unwrap();
        let track = build_track(&playlist, TrackKind::Video).unwrap();
        let ranges = vec![TimeRange::new("A", 12_000_000, 18_000_000)];
        let mut plan = build_plan(PlanInputs {
            source_identity: "x".into(),
            quality: "best".into(),
            rendition: "x".into(),
            audio_rendition: None,
            video: &track,
            audio: None,
            full: false,
            ranges: &ranges,
            allow_predecessors: true,
            max_predecessors: 3,
        })
        .unwrap();
        struct Never;
        impl SegmentProbe for Never {
            fn is_decodable_start(
                &self,
                _: usize,
                _: TrackKind,
                _: &PlannedSegment,
            ) -> Result<bool> {
                Ok(false)
            }
        }
        let err = resolve_decode_dependencies(&mut plan, &Never).unwrap_err();
        assert_eq!(err.code, "media_error");
        assert!(
            err.message.contains("no predecessor exists in epoch"),
            "{}",
            err.message
        );
    }

    #[test]
    fn selects_quality_variants() {
        let text = "#EXTM3U\n\
            #EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"aud\",NAME=\"a\",DEFAULT=YES,URI=\"a.m3u8\"\n\
            #EXT-X-STREAM-INF:BANDWIDTH=800000,RESOLUTION=640x360,AUDIO=\"aud\"\nlow.m3u8\n\
            #EXT-X-STREAM-INF:BANDWIDTH=2500000,RESOLUTION=1280x720,AUDIO=\"aud\"\nhigh.m3u8\n";
        let master =
            crate::parser::parse_master_playlist(text.as_bytes(), "http://127.0.0.1/m.m3u8")
                .unwrap();
        assert!(select_variant(&master, "best")
            .unwrap()
            .variant
            .uri
            .ends_with("high.m3u8"));
        assert!(select_variant(&master, "worst")
            .unwrap()
            .variant
            .uri
            .ends_with("low.m3u8"));
        assert!(select_variant(&master, "360p")
            .unwrap()
            .variant
            .uri
            .ends_with("low.m3u8"));
        assert!(select_variant(&master, "360")
            .unwrap()
            .variant
            .uri
            .ends_with("low.m3u8"));
        assert!(select_variant(&master, "#2")
            .unwrap()
            .variant
            .uri
            .ends_with("high.m3u8"));
        assert!(select_variant(&master, "1080p").is_err());
        assert!(select_variant(&master, "#3").is_err());
    }
}
