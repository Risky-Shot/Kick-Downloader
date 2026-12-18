//! HLS playlist parsing, rendition selection, timeline building and the pure
//! range planner. No network or media I/O happens in this crate.

pub mod parser;
pub mod planner;
pub mod timeline;

pub use parser::{
    parse_master_playlist, parse_media_playlist, parse_playlist, AudioRendition, ByteRange,
    InitSection, MasterPlaylist, MasterVariant, MediaPlaylist, MediaSegment, ParsedPlaylist,
    ResolvedByteRange,
};
pub use planner::{
    build_plan, resolve_decode_dependencies, select_variant, validate_ranges, DependencyRecord,
    Plan, PlanInputs, PlannedResource, PlannedSegment, RangePlan, RangeTrackPlan, ResourceKey,
    SegmentProbe, SelectedVariant,
};
pub use timeline::{build_track, Track, TrackKind, TrackSegment};
