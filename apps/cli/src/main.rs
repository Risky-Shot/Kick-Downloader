//! kickdl command line interface: inspect, plan, download, resume and cancel.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use clap::{Args, Parser, Subcommand, ValueEnum};
use kickdl_core::{
    format_time_us, parse_range_arg, redact_url, AppError, ErrorKind, OutputMode, ProgressEvent,
    Result, TimeRange, TrimMode,
};
use kickdl_downloader::{
    compute_job_id, download_plan, download_url_to_file, persist_plan, DownloadConfig,
    DownloadContext, DownloadReport, HttpClient, JobPaths, ProgressCallback,
};
use kickdl_hls::{
    build_plan, parse_playlist, resolve_decode_dependencies, select_variant, AudioRendition,
    MasterPlaylist, MediaPlaylist, ParsedPlaylist, Plan, PlanInputs, Track, TrackKind,
};
use kickdl_media::probe::{first_segments, probe_media, probe_segment_decodable, MapProbe};
use kickdl_media::{
    detect_video_encoder, export_local, export_plan, write_local_manifests, ExportRequest,
    FfmpegTools, LocalExportRequest, VideoEncoder,
};
use kickdl_providers::{
    Capability, FixtureProvider, KickProvider, KickProviderConfig, Provider, ResolvedSource,
};
use kickdl_storage::{JobRecord, OutputRecord, Storage};
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

#[derive(Parser, Debug)]
#[command(name = "kickdl", version, about = "Selective HLS VOD downloader")]
struct Cli {
    /// Enable the explicit loopback HTTP fixture mode.
    #[arg(long, global = true, env = "KICKDL_FIXTURE")]
    fixture: bool,
    /// Base URL of the local fixture server.
    #[arg(
        long,
        global = true,
        env = "KICKDL_FIXTURE_BASE",
        default_value = "http://127.0.0.1:8787"
    )]
    fixture_base: String,
    /// Allow loopback HTTP for tests without the fixture provider id.
    #[arg(long, global = true)]
    allow_loopback: bool,
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Inspect a source without fetching media.
    Inspect {
        #[arg(long)]
        source: String,
        #[arg(long, default_value = "best")]
        quality: String,
        #[arg(long)]
        json: bool,
    },
    /// Build a plan with playlists only. Makes no media requests.
    Plan {
        #[arg(long)]
        source: String,
        #[arg(long = "range")]
        ranges: Vec<String>,
        #[arg(long)]
        full: bool,
        #[arg(long, default_value = "best")]
        quality: String,
        #[arg(long, value_enum, default_value = "separate")]
        output: OutputArg,
        #[arg(long, value_enum, default_value = "fast")]
        mode: ModeArg,
        #[arg(long, default_value = "./exports")]
        dest: String,
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Download planned resources and export playable MP4 files.
    Download(DownloadArgs),
    /// Resume an interrupted job, reusing verified resources.
    Resume(DownloadArgs),
    /// Request cancellation of a running job through its owned job folder.
    Cancel {
        #[arg(long)]
        dest: String,
        #[arg(long)]
        job_id: String,
    },
    /// List persisted jobs for a destination.
    List {
        #[arg(long, default_value = "./exports")]
        dest: String,
    },
}

#[derive(Args, Debug, Clone)]
struct DownloadArgs {
    #[arg(long)]
    source: String,
    #[arg(long = "range")]
    ranges: Vec<String>,
    #[arg(long)]
    full: bool,
    #[arg(long, default_value = "best")]
    quality: String,
    #[arg(long, value_enum, default_value = "separate")]
    output: OutputArg,
    #[arg(long, value_enum, default_value = "accurate")]
    mode: ModeArg,
    #[arg(long, default_value = "./exports")]
    dest: String,
    #[arg(long)]
    name: Option<String>,
    #[arg(long, value_enum, default_value = "auto")]
    encoder: EncoderArg,
    #[arg(long)]
    json: bool,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum OutputArg {
    Separate,
    Merged,
}

impl From<OutputArg> for OutputMode {
    fn from(value: OutputArg) -> Self {
        match value {
            OutputArg::Separate => OutputMode::Separate,
            OutputArg::Merged => OutputMode::Merged,
        }
    }
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum ModeArg {
    Accurate,
    Fast,
}

impl From<ModeArg> for TrimMode {
    fn from(value: ModeArg) -> Self {
        match value {
            ModeArg::Accurate => TrimMode::Accurate,
            ModeArg::Fast => TrimMode::Fast,
        }
    }
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum EncoderArg {
    Auto,
    Cpu,
    Nvenc,
}

struct GlobalOptions {
    fixture: bool,
    fixture_base: String,
    allow_loopback: bool,
}

impl GlobalOptions {
    fn loopback(&self) -> bool {
        self.fixture || self.allow_loopback
    }
}

fn parse_ranges(args: &[String]) -> Result<Vec<TimeRange>> {
    let mut out = Vec::new();
    for (index, raw) in args.iter().enumerate() {
        let (id, spec) = match raw.split_once('=') {
            Some((id, spec)) => (id.trim().to_string(), spec),
            None => {
                let default_id = if index < 26 {
                    ((b'A' + index as u8) as char).to_string()
                } else {
                    format!("R{}", index + 1)
                };
                (default_id, raw.as_str())
            }
        };
        let (start_us, end_us) = parse_range_arg(spec)?;
        out.push(TimeRange::new(id, start_us, end_us));
    }
    Ok(out)
}

fn plan_report(plan: &Plan, playlists_fetched: usize) -> Value {
    let ranges: Vec<Value> = plan
        .ranges
        .iter()
        .map(|range| {
            let tracks: Vec<Value> = range
                .tracks
                .iter()
                .map(|track| {
                    json!({
                        "track": track.track.as_str(),
                        "segment_count": track.segments.len(),
                        "first_sequence": track.segments.first().map(|s| s.sequence),
                        "last_sequence": track.segments.last().map(|s| s.sequence),
                        "first_start_us": track.first_start_us,
                        "last_end_us": track.last_end_us,
                        "front_trim_us": track.front_trim_us,
                        "tail_trim_us": track.tail_trim_us,
                        "selection_duration_us": track.selection_duration_us,
                    })
                })
                .collect();
            json!({
                "id": range.range.id,
                "start_us": range.range.start_us,
                "end_us": range.range.end_us,
                "start": format_time_us(range.range.start_us),
                "end": format_time_us(range.range.end_us),
                "duration_us": range.range.duration_us(),
                "duration": format_time_us(range.range.duration_us()),
                "tracks": tracks,
            })
        })
        .collect();
    let resources: Vec<Value> = plan
        .resources
        .iter()
        .map(|r| {
            json!({
                "resource_key": r.key.cache_key(),
                "uri_identity": r.key.uri_identity,
                "track": r.key.track.as_str(),
                "init": r.init,
                "epoch": r.epoch,
                "sequence": r.sequence,
                "byte_range": r.byte_range.as_ref().map(|b| json!({"offset": b.offset, "length": b.length})),
                "estimated_bytes": r.estimated_bytes,
                "duration_us": r.duration_us,
            })
        })
        .collect();
    json!({
        "source": plan.source_identity,
        "source_version": plan.source_version,
        "quality": plan.quality,
        "rendition": plan.rendition,
        "audio_rendition": plan.audio_rendition,
        "full": plan.full,
        "playlists_fetched": playlists_fetched,
        "nominal_duration_us": plan.nominal_duration_us,
        "nominal_duration": format_time_us(plan.nominal_duration_us),
        "unique_transfer_duration_us": plan.unique_transfer_duration_us,
        "unique_transfer_duration": format_time_us(plan.unique_transfer_duration_us),
        "resource_count": plan.resources.len(),
        "estimated_bytes": plan.estimated_bytes,
        "ranges": ranges,
        "resources": resources,
        "required_dependencies": plan.dependencies,
        "unresolved_pre_roll": plan.unresolved_pre_roll,
        "warnings": plan.warnings,
    })
}

#[allow(clippy::too_many_arguments)]
fn emit_event(
    job_id: &str,
    revision: &AtomicU64,
    stage: &str,
    verified: usize,
    total: usize,
    bytes: u64,
    bytes_total: Option<u64>,
    message: Option<String>,
) {
    let event = ProgressEvent {
        job_id: job_id.to_string(),
        revision: revision.fetch_add(1, Ordering::SeqCst) + 1,
        stage: stage.to_string(),
        verified_resources: verified,
        total_resources: total,
        bytes_downloaded: bytes,
        bytes_total,
        speed_bps: None,
        eta_secs: None,
        message,
    };
    if let Ok(line) = serde_json::to_string(&event) {
        eprintln!("{line}");
    }
}

struct HlsBuild {
    plan: Plan,
    playlists_fetched: usize,
    variants: Vec<Value>,
}

async fn build_hls_plan(
    http: &HttpClient,
    url: &str,
    quality: &str,
    full: bool,
    ranges: &[TimeRange],
    cancel: &CancellationToken,
) -> Result<HlsBuild> {
    let (bytes, final_url) = http.fetch_playlist(url, cancel).await?;
    let parsed = parse_playlist(&bytes, &final_url)?;
    let mut playlists_fetched = 1usize;
    let mut variants_info = Vec::new();
    let (video_playlist, audio_playlist, rendition, audio_rendition, quality_label): (
        MediaPlaylist,
        Option<MediaPlaylist>,
        String,
        Option<String>,
        String,
    ) = match parsed {
        ParsedPlaylist::Media(media) => (
            media,
            None,
            "direct media playlist".to_string(),
            None,
            quality.to_string(),
        ),
        ParsedPlaylist::Master(master) => {
            for v in &master.variants {
                variants_info.push(json!({
                    "uri_identity": redact_url(&v.uri),
                    "bandwidth": v.bandwidth,
                    "resolution": v.resolution,
                    "codecs": v.codecs,
                    "audio_group": v.audio_group,
                }));
            }
            let selected = select_variant(&master, quality)?;
            let variant_desc = format_variant_description(&master, &selected.variant);
            let audio_choice: Option<AudioRendition> = selected.audio.clone();
            let (vbytes, vfinal) = http.fetch_playlist(&selected.variant.uri, cancel).await?;
            playlists_fetched += 1;
            let vmedia = match parse_playlist(&vbytes, &vfinal)? {
                ParsedPlaylist::Media(m) => m,
                ParsedPlaylist::Master(_) => {
                    return Err(AppError::invalid_request(
                        "variant playlist is another master playlist",
                    ))
                }
            };
            let (amedia, adesc) = match &audio_choice {
                Some(audio) => {
                    let uri = audio.uri.as_ref().ok_or_else(|| {
                        AppError::invalid_request("selected audio rendition has no URI")
                    })?;
                    let (abytes, afinal) = http.fetch_playlist(uri, cancel).await?;
                    playlists_fetched += 1;
                    let amedia = match parse_playlist(&abytes, &afinal)? {
                        ParsedPlaylist::Media(m) => m,
                        ParsedPlaylist::Master(_) => {
                            return Err(AppError::invalid_request(
                                "audio playlist is a master playlist",
                            ))
                        }
                    };
                    (
                        Some(amedia),
                        Some(format!(
                            "{} ({})",
                            audio.name,
                            audio.language.clone().unwrap_or_else(|| "und".to_string())
                        )),
                    )
                }
                None => (None, None),
            };
            (vmedia, amedia, variant_desc, adesc, quality.to_string())
        }
    };
    let video_track = kickdl_hls::build_track(&video_playlist, TrackKind::Video)?;
    let audio_track = match &audio_playlist {
        Some(media) => Some(kickdl_hls::build_track(media, TrackKind::Audio)?),
        None => None,
    };
    let plan = build_plan(PlanInputs {
        source_identity: redact_url(&final_url),
        quality: quality_label,
        rendition,
        audio_rendition,
        video: &video_track,
        audio: audio_track.as_ref(),
        full,
        ranges,
        allow_predecessors: true,
        max_predecessors: 3,
    })?;
    Ok(HlsBuild {
        plan,
        playlists_fetched,
        variants: variants_info,
    })
}

fn format_variant_description(
    master: &MasterPlaylist,
    variant: &kickdl_hls::MasterVariant,
) -> String {
    let ordinal = master
        .variants
        .iter()
        .position(|v| v.uri == variant.uri)
        .map(|i| i + 1)
        .unwrap_or(0);
    let resolution = variant
        .resolution
        .map(|(w, h)| format!("{w}x{h}"))
        .unwrap_or_else(|| "unknown".to_string());
    format!("variant #{ordinal} {resolution} {} bps", variant.bandwidth)
}

async fn hls_plan_for_download(
    http: &HttpClient,
    url: &str,
    quality: &str,
    full: bool,
    ranges: &[TimeRange],
    cancel: &CancellationToken,
) -> Result<HlsBuild> {
    build_hls_plan(http, url, quality, full, ranges, cancel).await
}

async fn inspect_hls(
    http: &HttpClient,
    url: &str,
    quality: &str,
    cancel: &CancellationToken,
) -> Result<Value> {
    let (bytes, final_url) = http.fetch_playlist(url, cancel).await?;
    let parsed = parse_playlist(&bytes, &final_url)?;
    let mut playlists_fetched = 1usize;
    let mut variants = Vec::new();
    let (video_playlist, audio_track, rendition, audio_rendition) = match parsed {
        ParsedPlaylist::Media(media) => (media, None, "direct media playlist".to_string(), None),
        ParsedPlaylist::Master(master) => {
            for v in &master.variants {
                variants.push(json!({
                    "uri_identity": redact_url(&v.uri),
                    "bandwidth": v.bandwidth,
                    "resolution": v.resolution,
                    "codecs": v.codecs,
                }));
            }
            let selected = select_variant(&master, quality)?;
            let rendition = format_variant_description(&master, &selected.variant);
            let (vbytes, vfinal) = http.fetch_playlist(&selected.variant.uri, cancel).await?;
            playlists_fetched += 1;
            let vmedia = match parse_playlist(&vbytes, &vfinal)? {
                ParsedPlaylist::Media(m) => m,
                ParsedPlaylist::Master(_) => {
                    return Err(AppError::invalid_request(
                        "variant playlist is a master playlist",
                    ))
                }
            };
            let (audio_track, audio_rendition) = match &selected.audio {
                Some(audio) => {
                    let uri = audio.uri.as_ref().ok_or_else(|| {
                        AppError::invalid_request("selected audio rendition has no URI")
                    })?;
                    let (abytes, afinal) = http.fetch_playlist(uri, cancel).await?;
                    playlists_fetched += 1;
                    let amedia = match parse_playlist(&abytes, &afinal)? {
                        ParsedPlaylist::Media(m) => m,
                        ParsedPlaylist::Master(_) => {
                            return Err(AppError::invalid_request(
                                "audio playlist is a master playlist",
                            ))
                        }
                    };
                    (
                        Some(kickdl_hls::build_track(&amedia, TrackKind::Audio)?),
                        Some(audio.name.clone()),
                    )
                }
                None => (None, None),
            };
            (vmedia, audio_track, rendition, audio_rendition)
        }
    };
    let video_track = kickdl_hls::build_track(&video_playlist, TrackKind::Video)?;
    let duration_us = video_track.duration_us;
    Ok(json!({
        "source_type": "hls_playlist",
        "source": redact_url(&final_url),
        "duration_us": duration_us,
        "duration": format_time_us(duration_us),
        "playlists_fetched": playlists_fetched,
        "rendition": rendition,
        "audio_rendition": audio_rendition,
        "variants": variants,
        "video_segments": video_track.segments.len(),
        "audio_segments": audio_track.as_ref().map(|t| t.segments.len()),
        "media_requests": 0,
    }))
}

async fn provider_resolve(
    source: &str,
    opts: &GlobalOptions,
    kick: &KickProvider,
) -> Result<ResolvedSource> {
    if source == "fixture-vod-4h" || (opts.fixture && source.starts_with("fixture-")) {
        if !opts.fixture {
            return Err(AppError::capability_unsupported(
                "fixture source",
                "Run with --fixture (and start the local fixture server) to use fixture sources.",
            ));
        }
        let provider = FixtureProvider::new(opts.fixture_base.clone());
        return provider.resolve(source);
    }
    kick.resolve_source(source).await
}

async fn command_inspect(source: String, quality: String, opts: &GlobalOptions) -> Result<Value> {
    let kick_config = KickProviderConfig {
        allow_loopback_http: opts.loopback(),
        ..KickProviderConfig::default()
    };
    let kick = KickProvider::new(kick_config)?;
    let caps = kick.capabilities();
    let caps_json = serde_json::to_value(caps.entries()).unwrap_or(Value::Null);
    let resolved = provider_resolve(&source, opts, &kick).await?;
    let cancel = CancellationToken::new();
    let result = match resolved {
        ResolvedSource::Channel { channel } => {
            let lookup = kick.lookup_channel(&channel.slug).await;
            match lookup {
                Ok(meta) => json!({
                    "source_type": "channel",
                    "channel": meta,
                    "actions": ["inspect"],
                    "unavailable": "VOD listing, clip listing and channel download are not verified public API capabilities. Open a public VOD page link in Source to download a VOD.",
                }),
                Err(err) => json!({
                    "source_type": "channel",
                    "channel_ref": {"provider": channel.provider, "slug": channel.slug, "url": channel.url},
                    "lookup_error": err.to_json(),
                }),
            }
        }
        ResolvedSource::UnsupportedPage {
            provider,
            media_type,
            page_url,
            recovery,
        } => json!({
            "source_type": "unsupported_page",
            "provider": provider,
            "media_type": media_type,
            "page_url": redact_url(&page_url),
            "official_link": page_url,
            "recovery": recovery,
            "capabilities": caps_json,
        }),
        ResolvedSource::KickVod { url, metadata } => {
            let config = DownloadConfig {
                allow_loopback_http: opts.loopback(),
                ..DownloadConfig::default()
            };
            let ctx = DownloadContext::new(config)?;
            let mut report = inspect_hls(&ctx.http, &url, &quality, &cancel).await?;
            if let Some(obj) = report.as_object_mut() {
                obj.insert("source_type".to_string(), json!("kick_vod"));
                obj.insert("media_type".to_string(), json!("hls_playlist"));
                obj.insert(
                    "page_url".to_string(),
                    json!(redact_url(&metadata.page_url)),
                );
                obj.insert("title".to_string(), json!(metadata.title));
                obj.insert("channel".to_string(), json!(metadata.channel_name));
                obj.insert(
                    "kick_vod".to_string(),
                    serde_json::to_value(&metadata).unwrap_or(Value::Null),
                );
                obj.insert("capabilities".to_string(), caps_json.clone());
            }
            report
        }
        ResolvedSource::HlsPlaylist { url } => {
            let config = DownloadConfig {
                allow_loopback_http: opts.loopback(),
                ..DownloadConfig::default()
            };
            let ctx = DownloadContext::new(config)?;
            let mut report = inspect_hls(&ctx.http, &url, &quality, &cancel).await?;
            if let Some(obj) = report.as_object_mut() {
                obj.insert("capabilities".to_string(), caps_json.clone());
            }
            report
        }
        ResolvedSource::DirectMp4 { url } => json!({
            "source_type": "direct_mp4",
            "source": redact_url(&url),
            "full_download_only": true,
            "partial_download_supported": false,
            "recovery": "Remote MP4 partial downloads are not supported. Use --full to stream the whole file, or download it and import the local file for trimming.",
            "media_requests": 0,
        }),
        ResolvedSource::LocalFile { path } => {
            let tools = FfmpegTools::discover();
            let info = probe_media(&tools.ffprobe, Path::new(&path)).await?;
            json!({
                "source_type": "local_file",
                "path": path,
                "duration_us": info.duration_us,
                "duration": format_time_us(info.duration_us),
                "has_video": info.has_video,
                "has_audio": info.has_audio,
                "video_codec": info.video_codec,
                "audio_codec": info.audio_codec,
                "width": info.width,
                "height": info.height,
                "media_requests": 0,
            })
        }
    };
    let mut base = json!({
        "ok": true,
        "command": "inspect",
        "capabilities": caps_json,
    });
    if let (Some(base_obj), Some(res_obj)) = (base.as_object_mut(), result.as_object()) {
        for (k, v) in res_obj {
            base_obj.insert(k.clone(), v.clone());
        }
    }
    Ok(base)
}

#[allow(clippy::too_many_arguments)]
async fn command_plan(
    source: String,
    range_args: &[String],
    full: bool,
    quality: String,
    output: OutputMode,
    mode: TrimMode,
    dest: String,
    name: Option<String>,
    opts: &GlobalOptions,
) -> Result<Value> {
    let ranges = parse_ranges(range_args)?;
    let kick = KickProvider::new(KickProviderConfig {
        allow_loopback_http: opts.loopback(),
        ..KickProviderConfig::default()
    })?;
    let resolved = provider_resolve(&source, opts, &kick).await?;
    let cancel = CancellationToken::new();
    let report = match resolved {
        ResolvedSource::KickVod { url, metadata } => {
            let config = DownloadConfig {
                allow_loopback_http: opts.loopback(),
                ..DownloadConfig::default()
            };
            let ctx = DownloadContext::new(config)?;
            let built = build_hls_plan(&ctx.http, &url, &quality, full, &ranges, &cancel).await?;
            let mut value = plan_report(&built.plan, built.playlists_fetched);
            if let Some(obj) = value.as_object_mut() {
                obj.insert("ok".to_string(), json!(true));
                obj.insert("command".to_string(), json!("plan"));
                obj.insert("source_type".to_string(), json!("kick_vod"));
                obj.insert("media_type".to_string(), json!("hls_playlist"));
                obj.insert(
                    "page_url".to_string(),
                    json!(redact_url(&metadata.page_url)),
                );
                obj.insert("title".to_string(), json!(metadata.title));
                obj.insert("channel".to_string(), json!(metadata.channel_name));
                obj.insert(
                    "kick_vod".to_string(),
                    serde_json::to_value(&metadata).unwrap_or(Value::Null),
                );
                obj.insert("variants".to_string(), json!(built.variants));
            }
            value
        }
        ResolvedSource::HlsPlaylist { url } => {
            let config = DownloadConfig {
                allow_loopback_http: opts.loopback(),
                ..DownloadConfig::default()
            };
            let ctx = DownloadContext::new(config)?;
            let built = build_hls_plan(&ctx.http, &url, &quality, full, &ranges, &cancel).await?;
            let mut value = plan_report(&built.plan, built.playlists_fetched);
            if let Some(obj) = value.as_object_mut() {
                obj.insert("ok".to_string(), json!(true));
                obj.insert("command".to_string(), json!("plan"));
                obj.insert("source_type".to_string(), json!("hls_playlist"));
                obj.insert("variants".to_string(), json!(built.variants));
            }
            value
        }
        ResolvedSource::LocalFile { path } => {
            let tools = FfmpegTools::discover();
            let info = probe_media(&tools.ffprobe, Path::new(&path)).await?;
            let range_list = if full {
                if !ranges.is_empty() {
                    return Err(AppError::invalid_request(
                        "full and ranges cannot both be set",
                    ));
                }
                vec![TimeRange::new("full", 0, info.duration_us)]
            } else {
                kickdl_hls::validate_ranges(&ranges, info.duration_us, false)?;
                ranges.clone()
            };
            let nominal: u64 = range_list.iter().map(|r| r.duration_us()).sum();
            json!({
                "ok": true,
                "command": "plan",
                "source_type": "local_file",
                "path": path,
                "source": format!("file:{path}"),
                "duration_us": info.duration_us,
                "duration": format_time_us(info.duration_us),
                "full": full,
                "nominal_duration_us": nominal,
                "nominal_duration": format_time_us(nominal),
                "unique_transfer_duration_us": 0,
                "unique_transfer_duration": "00:00:00",
                "media_requests": 0,
                "ranges": range_list,
                "output": output_name_str(output),
                "mode": mode_name_str(mode),
                "destination": dest,
                "name": name,
            })
        }
        ResolvedSource::DirectMp4 { url } => {
            if !ranges.is_empty() || !full {
                return Err(AppError::new(
                    ErrorKind::UnsupportedCapability,
                    "remote_mp4_partial_unsupported",
                    "remote MP4 partial download is not supported and planning does not fetch media",
                    "Use --full to stream the whole remote MP4, or download it manually and import the local file for range trimming.",
                ));
            }
            json!({
                "ok": true,
                "command": "plan",
                "source_type": "direct_mp4",
                "source": redact_url(&url),
                "full": true,
                "mode": "stream_copy",
                "media_requests": 0,
                "nominal_duration_us": null,
                "note": "Duration is unknown until the explicit full download completes.",
            })
        }
        ResolvedSource::UnsupportedPage {
            page_url, recovery, ..
        } => {
            return Err(AppError::capability_unsupported(
                "page media resolution",
                format!("{recovery} (page: {})", redact_url(&page_url)),
            ));
        }
        ResolvedSource::Channel { channel } => {
            return Err(AppError::capability_unsupported(
                "channel archive download",
                format!(
                    "Channel {} cannot be downloaded through a verified public API. Use https://dashboard.kick.com/studio/vods for your own VODs, then import the local file.",
                    channel.slug
                ),
            ));
        }
    };
    Ok(report)
}

fn output_name_str(output: OutputMode) -> &'static str {
    match output {
        OutputMode::Separate => "separate",
        OutputMode::Merged => "merged",
    }
}

fn mode_name_str(mode: TrimMode) -> &'static str {
    match mode {
        TrimMode::Accurate => "accurate",
        TrimMode::Fast => "fast",
    }
}

async fn select_encoder(arg: EncoderArg, tools: &FfmpegTools) -> VideoEncoder {
    match arg {
        EncoderArg::Cpu => VideoEncoder::Cpu,
        EncoderArg::Nvenc => VideoEncoder::Nvenc,
        EncoderArg::Auto => detect_video_encoder(&tools.ffmpeg).await,
    }
}

async fn command_download(args: DownloadArgs, opts: &GlobalOptions) -> Result<Value> {
    let ranges = parse_ranges(&args.ranges)?;
    let output: OutputMode = args.output.into();
    let mode: TrimMode = args.mode.into();
    let kick = KickProvider::new(KickProviderConfig {
        allow_loopback_http: opts.loopback(),
        ..KickProviderConfig::default()
    })?;
    let resolved = provider_resolve(&args.source, opts, &kick).await?;
    match resolved {
        ResolvedSource::KickVod { url, metadata } => {
            download_hls(
                args,
                ranges,
                output,
                mode,
                url,
                opts,
                "kick_vod",
                Some(metadata),
            )
            .await
        }
        ResolvedSource::HlsPlaylist { url } => {
            download_hls(args, ranges, output, mode, url, opts, "hls_playlist", None).await
        }
        ResolvedSource::LocalFile { path } => {
            download_local(args, ranges, output, mode, path).await
        }
        ResolvedSource::DirectMp4 { url } => {
            download_remote_mp4(args, output, mode, url, opts).await
        }
        ResolvedSource::UnsupportedPage {
            page_url, recovery, ..
        } => Err(AppError::capability_unsupported(
            "page media resolution",
            format!("{recovery} (page: {})", redact_url(&page_url)),
        )),
        ResolvedSource::Channel { channel } => Err(AppError::capability_unsupported(
            "channel archive download",
            format!(
                "Channel {} cannot be downloaded through a verified public API. Use https://dashboard.kick.com/studio/vods for your own VODs, then import the local file.",
                channel.slug
            ),
        )),
    }
}

#[allow(clippy::too_many_arguments)]
async fn download_hls(
    args: DownloadArgs,
    ranges: Vec<TimeRange>,
    output: OutputMode,
    mode: TrimMode,
    url: String,
    opts: &GlobalOptions,
    source_type: &'static str,
    kick_vod: Option<kickdl_providers::KickVodMetadata>,
) -> Result<Value> {
    let cancel = CancellationToken::new();
    let ctrl_c_cancel = cancel.clone();
    let ctrl_c = tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            ctrl_c_cancel.cancel();
        }
    });
    let config = DownloadConfig {
        allow_loopback_http: opts.loopback(),
        ..DownloadConfig::default()
    };
    let ctx = DownloadContext::new(config)?;
    let built =
        hls_plan_for_download(&ctx.http, &url, &args.quality, args.full, &ranges, &cancel).await?;
    let mut plan = built.plan;
    let destination = PathBuf::from(&args.dest);
    let job_base = compute_job_id(
        &plan.source_identity,
        &args.quality,
        args.full,
        &ranges,
        output_name_str(output),
        mode_name_str(mode),
        "mp4",
    );
    let version_prefix: String = plan.source_version.chars().take(8).collect();
    let job_id = format!("{job_base}-{version_prefix}");
    let paths = JobPaths::new(&destination, &job_id)?;
    paths.ensure()?;
    let storage = Storage::open(destination.join(".kickdl").join("state.sqlite3"))?;
    let job_record = JobRecord {
        job_id: job_id.clone(),
        source_identity: plan.source_identity.clone(),
        source_version: plan.source_version.clone(),
        quality: args.quality.clone(),
        output: output_name_str(output).to_string(),
        mode: mode_name_str(mode).to_string(),
        container: "mp4".to_string(),
        destination: destination.display().to_string(),
        state: "planning".to_string(),
        error_code: None,
        error_message: None,
    };
    storage.upsert_job(job_record).await?;
    // A changed source version must not reuse stale resources from another job.
    if let Some(existing) = storage.get_job(&job_id).await? {
        if existing.source_version != plan.source_version && existing.state != "planning" {
            return Err(AppError::source_changed(
                "source timeline changed since the last run",
            ));
        }
    }
    persist_plan(&storage, &job_id, &plan).await?;
    storage
        .update_job_state(&job_id, "downloading", None, None)
        .await?;

    let revision = Arc::new(AtomicU64::new(0));
    let rev_cb = revision.clone();
    let jid_cb = job_id.clone();
    let callback: ProgressCallback = Arc::new(move |event: ProgressEvent| {
        let mut ev = event;
        ev.job_id = jid_cb.clone();
        ev.revision = rev_cb.fetch_add(1, Ordering::SeqCst) + 1;
        if let Ok(line) = serde_json::to_string(&ev) {
            eprintln!("{line}");
        }
    });

    let mut report = match download_plan(
        &plan,
        &paths,
        &job_id,
        Some(&storage),
        &ctx,
        Some(callback.clone()),
    )
    .await
    {
        Ok(report) => report,
        Err(err) => {
            let state = if err.kind == ErrorKind::Cancelled {
                "cancelled"
            } else {
                "failed"
            };
            let _ = storage
                .update_job_state(&job_id, state, Some(err.code), Some(&err.message))
                .await;
            ctrl_c.abort();
            return Err(err);
        }
    };

    // Inspect a decodable start locally and extend dependencies if needed.
    let tools = FfmpegTools::discover();
    if plan.allow_predecessors {
        let mut decodable: HashMap<String, bool> = HashMap::new();
        let probes = first_segments(&plan);
        for (_, _, segment) in &probes {
            let key = segment.key.cache_key();
            if decodable.contains_key(&key) {
                continue;
            }
            let found = report
                .resources
                .iter()
                .find(|r| r.resource_key == key)
                .ok_or_else(|| {
                    AppError::media("selected segment is missing from the verified cache")
                })?;
            let path = paths.job_dir.join(&found.relative_path);
            let ok = probe_segment_decodable(&tools.ffprobe, &path).await?;
            decodable.insert(key, ok);
        }
        let before = plan.resources.len();
        let probe = MapProbe {
            decodable: &decodable,
        };
        resolve_decode_dependencies(&mut plan, &probe)?;
        if plan.resources.len() > before {
            persist_plan(&storage, &job_id, &plan).await?;
            emit_event(
                &job_id,
                &revision,
                "downloading",
                report.resources.len(),
                plan.resources.len(),
                report.bytes_total,
                plan.estimated_bytes,
                Some("fetching predecessor dependencies".to_string()),
            );
            let extra = download_plan(
                &plan,
                &paths,
                &job_id,
                Some(&storage),
                &ctx,
                Some(callback.clone()),
            )
            .await?;
            report.downloaded_count += extra.downloaded_count;
            report.reused_count += extra.reused_count;
            report.bytes_downloaded += extra.bytes_downloaded;
            report.resources = extra.resources;
            report.total_resources = plan.resources.len();
            report.bytes_total = extra.bytes_total;
        }
    }

    storage
        .update_job_state(&job_id, "processing", None, None)
        .await?;
    emit_event(
        &job_id,
        &revision,
        "processing",
        report.resources.len(),
        plan.resources.len(),
        report.bytes_total,
        plan.estimated_bytes,
        Some("writing local manifests".to_string()),
    );
    let resource_map: HashMap<String, String> = report
        .resources
        .iter()
        .map(|r| (r.resource_key.clone(), r.relative_path.clone()))
        .collect();
    let manifests = write_local_manifests(&plan, &paths.manifests_dir, &resource_map)?;
    tools.check().await?;
    let encoder = if mode == TrimMode::Fast {
        VideoEncoder::Cpu
    } else {
        select_encoder(args.encoder, &tools).await
    };
    // Keep watching the cancel marker while FFmpeg runs. The download phase
    // has its own watcher; this one covers manifest writing and export.
    let cancel_marker_task = {
        let marker = paths.cancel_marker();
        let token = cancel.clone();
        tokio::spawn(async move {
            loop {
                if marker.exists() {
                    token.cancel();
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
        })
    };
    let export_result = export_plan(ExportRequest {
        plan: &plan,
        manifests: &manifests,
        destination: &destination,
        temp_dir: &paths.tmp_dir,
        output,
        mode,
        base_name: args.name.as_deref(),
        tools: &tools,
        encoder,
        cancel: cancel.clone(),
    })
    .await;
    cancel_marker_task.abort();
    let export_report = match export_result {
        Ok(export) => export,
        Err(err) => {
            let state = if err.kind == ErrorKind::Cancelled {
                "cancelled"
            } else {
                "failed"
            };
            let _ = storage
                .update_job_state(&job_id, state, Some(err.code), Some(&err.message))
                .await;
            ctrl_c.abort();
            return Err(err);
        }
    };
    emit_event(
        &job_id,
        &revision,
        "validating",
        report.resources.len(),
        plan.resources.len(),
        report.bytes_total,
        plan.estimated_bytes,
        Some("validating exported files".to_string()),
    );
    for file in &export_report.files {
        storage
            .upsert_output(OutputRecord {
                job_id: job_id.clone(),
                output_id: file.output_id.clone(),
                range_id: file.range_id.clone(),
                path: file.path.clone(),
                duration_us: Some(file.duration_us),
                sha256: Some(file.sha256.clone()),
                state: "published".to_string(),
            })
            .await?;
    }
    storage
        .update_job_state(&job_id, "completed", None, None)
        .await?;
    emit_event(
        &job_id,
        &revision,
        "completed",
        report.resources.len(),
        plan.resources.len(),
        report.bytes_total,
        plan.estimated_bytes,
        None,
    );
    ctrl_c.abort();

    let mut final_report = plan_report(&plan, built.playlists_fetched);
    if let Some(obj) = final_report.as_object_mut() {
        obj.insert("ok".to_string(), json!(true));
        obj.insert("command".to_string(), json!("download"));
        obj.insert("source_type".to_string(), json!(source_type));
        if let Some(metadata) = &kick_vod {
            obj.insert("media_type".to_string(), json!("hls_playlist"));
            obj.insert(
                "page_url".to_string(),
                json!(redact_url(&metadata.page_url)),
            );
            obj.insert("title".to_string(), json!(metadata.title));
            obj.insert("channel".to_string(), json!(metadata.channel_name));
            obj.insert(
                "kick_vod".to_string(),
                serde_json::to_value(metadata).unwrap_or(Value::Null),
            );
        }
        obj.insert("job_id".to_string(), json!(job_id));
        obj.insert(
            "job_dir".to_string(),
            json!(paths.job_dir.display().to_string()),
        );
        obj.insert("output".to_string(), json!(output_name_str(output)));
        obj.insert("mode".to_string(), json!(mode_name_str(mode)));
        obj.insert("dest".to_string(), json!(destination.display().to_string()));
        obj.insert(
            "download".to_string(),
            json!({
                "total_resources": report.total_resources,
                "downloaded_count": report.downloaded_count,
                "reused_count": report.reused_count,
                "bytes_downloaded": report.bytes_downloaded,
                "bytes_total": report.bytes_total,
                "playlists_fetched": built.playlists_fetched,
            }),
        );
        obj.insert(
            "export".to_string(),
            json!({
                "encoder": export_report.encoder,
                "warnings": export_report.warnings,
                "files": export_report.files.iter().map(|f| json!({
                    "output_id": f.output_id,
                    "range_id": f.range_id,
                    "path": f.path,
                    "duration_us": f.duration_us,
                    "duration": format_time_us(f.duration_us),
                    "size": f.size,
                    "sha256": f.sha256,
                    "effective_bounds_us": f.effective_bounds_us,
                })).collect::<Vec<_>>(),
            }),
        );
    }
    Ok(final_report)
}

fn local_source_identity(path: &str) -> String {
    let canonical = std::fs::canonicalize(path)
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| path.to_string());
    format!("file:{canonical}")
}

async fn download_local(
    args: DownloadArgs,
    ranges: Vec<TimeRange>,
    output: OutputMode,
    mode: TrimMode,
    path: String,
) -> Result<Value> {
    let tools = FfmpegTools::discover();
    tools.check().await?;
    let info = probe_media(&tools.ffprobe, Path::new(&path)).await?;
    let destination = PathBuf::from(&args.dest);
    let source_identity = local_source_identity(&path);
    let job_base = compute_job_id(
        &source_identity,
        &args.quality,
        args.full,
        &ranges,
        output_name_str(output),
        mode_name_str(mode),
        "mp4",
    );
    let job_id = format!("{job_base}-local");
    let paths = JobPaths::new(&destination, &job_id)?;
    paths.ensure()?;
    let storage = Storage::open(destination.join(".kickdl").join("state.sqlite3"))?;
    storage
        .upsert_job(JobRecord {
            job_id: job_id.clone(),
            source_identity: source_identity.clone(),
            source_version: format!("local-{}us", info.duration_us),
            quality: args.quality.clone(),
            output: output_name_str(output).to_string(),
            mode: mode_name_str(mode).to_string(),
            container: "mp4".to_string(),
            destination: destination.display().to_string(),
            state: "processing".to_string(),
            error_code: None,
            error_message: None,
        })
        .await?;
    let cancel = CancellationToken::new();
    let encoder = if mode == TrimMode::Fast {
        VideoEncoder::Cpu
    } else {
        select_encoder(args.encoder, &tools).await
    };
    let export_report = match export_local(LocalExportRequest {
        input: Path::new(&path),
        ranges: &ranges,
        full: args.full,
        output,
        destination: &destination,
        temp_dir: &paths.tmp_dir,
        base_name: args.name.as_deref(),
        tools: &tools,
        encoder,
        cancel: cancel.clone(),
    })
    .await
    {
        Ok(report) => report,
        Err(err) => {
            let _ = storage
                .update_job_state(&job_id, "failed", Some(err.code), Some(&err.message))
                .await;
            return Err(err);
        }
    };
    for file in &export_report.files {
        storage
            .upsert_output(OutputRecord {
                job_id: job_id.clone(),
                output_id: file.output_id.clone(),
                range_id: file.range_id.clone(),
                path: file.path.clone(),
                duration_us: Some(file.duration_us),
                sha256: Some(file.sha256.clone()),
                state: "published".to_string(),
            })
            .await?;
    }
    storage
        .update_job_state(&job_id, "completed", None, None)
        .await?;
    if let Some(tx) = storage.get_job(&job_id).await.ok().flatten() {
        let _ = tx;
    }
    Ok(json!({
        "ok": true,
        "command": "download",
        "source_type": "local_file",
        "source": source_identity,
        "job_id": job_id,
        "job_dir": paths.job_dir.display().to_string(),
        "full": args.full,
        "output": output_name_str(output),
        "mode": mode_name_str(mode),
        "dest": destination.display().to_string(),
        "download": {
            "total_resources": 0,
            "downloaded_count": 0,
            "reused_count": 0,
            "bytes_downloaded": 0,
            "bytes_total": 0,
        },
        "export": {
            "encoder": export_report.encoder,
            "warnings": export_report.warnings,
            "files": export_report.files.iter().map(|f| json!({
                "output_id": f.output_id,
                "range_id": f.range_id,
                "path": f.path,
                "duration_us": f.duration_us,
                "duration": format_time_us(f.duration_us),
                "size": f.size,
                "sha256": f.sha256,
                "effective_bounds_us": f.effective_bounds_us,
            })).collect::<Vec<_>>(),
        },
    }))
}

async fn download_remote_mp4(
    args: DownloadArgs,
    output: OutputMode,
    mode: TrimMode,
    url: String,
    opts: &GlobalOptions,
) -> Result<Value> {
    if !args.full || !args.ranges.is_empty() {
        return Err(AppError::new(
            ErrorKind::UnsupportedCapability,
            "remote_mp4_partial_unsupported",
            "remote MP4 partial download is not supported",
            "Use --full to stream the whole MP4 on explicit download, or download it manually and import the local file for range trimming.",
        ));
    }
    let destination = PathBuf::from(&args.dest);
    let source_identity = redact_url(&url);
    let job_base = compute_job_id(
        &source_identity,
        &args.quality,
        true,
        &[],
        output_name_str(output),
        mode_name_str(mode),
        "mp4",
    );
    let job_id = format!("{job_base}-direct");
    let paths = JobPaths::new(&destination, &job_id)?;
    paths.ensure()?;
    let storage = Storage::open(destination.join(".kickdl").join("state.sqlite3"))?;
    storage
        .upsert_job(JobRecord {
            job_id: job_id.clone(),
            source_identity: source_identity.clone(),
            source_version: format!("direct-mp4-{}us", 0),
            quality: args.quality.clone(),
            output: output_name_str(output).to_string(),
            mode: "stream_copy".to_string(),
            container: "mp4".to_string(),
            destination: destination.display().to_string(),
            state: "downloading".to_string(),
            error_code: None,
            error_message: None,
        })
        .await?;
    let config = DownloadConfig {
        allow_loopback_http: opts.loopback(),
        ..DownloadConfig::default()
    };
    let ctx = DownloadContext::new(config)?;
    let temp_file = paths.tmp_dir.join(format!("input-{job_id}.mp4"));
    let (size, sha) = match download_url_to_file(&url, &temp_file, &ctx).await {
        Ok(v) => v,
        Err(err) => {
            let state = if err.kind == ErrorKind::Cancelled {
                "cancelled"
            } else {
                "failed"
            };
            let _ = storage
                .update_job_state(&job_id, state, Some(err.code), Some(&err.message))
                .await;
            return Err(err);
        }
    };
    let tools = FfmpegTools::discover();
    tools.check().await?;
    let info = match probe_media(&tools.ffprobe, &temp_file).await {
        Ok(info) => info,
        Err(err) => {
            let _ = storage
                .update_job_state(&job_id, "failed", Some(err.code), Some(&err.message))
                .await;
            return Err(err);
        }
    };
    if !info.has_video || info.duration_us == 0 {
        let err = AppError::media("downloaded MP4 is not a playable video");
        let _ = storage
            .update_job_state(&job_id, "failed", Some(err.code), Some(&err.message))
            .await;
        return Err(err);
    }
    storage
        .update_job_state(&job_id, "validating", None, None)
        .await?;
    let base = args.name.as_deref().unwrap_or("clip");
    let final_path = kickdl_media::publish_no_clobber(&temp_file, &destination, base)?;
    storage
        .upsert_output(OutputRecord {
            job_id: job_id.clone(),
            output_id: "clip".to_string(),
            range_id: None,
            path: final_path.display().to_string(),
            duration_us: Some(info.duration_us),
            sha256: Some(sha.clone()),
            state: "published".to_string(),
        })
        .await?;
    storage
        .update_job_state(&job_id, "completed", None, None)
        .await?;
    Ok(json!({
        "ok": true,
        "command": "download",
        "source_type": "direct_mp4",
        "source": source_identity,
        "job_id": job_id,
        "job_dir": paths.job_dir.display().to_string(),
        "full": true,
        "output": output_name_str(output),
        "mode": "stream_copy",
        "download": {
            "total_resources": 1,
            "downloaded_count": 1,
            "reused_count": 0,
            "bytes_downloaded": size,
            "bytes_total": size,
        },
        "export": {
            "encoder": "copy",
            "warnings": ["remote MP4 job streams the whole file and publishes it after validation".to_string()],
            "files": [{
                "output_id": "clip",
                "range_id": null,
                "path": final_path.display().to_string(),
                "duration_us": info.duration_us,
                "duration": format_time_us(info.duration_us),
                "size": size,
                "sha256": sha,
            }],
        },
    }))
}

async fn command_list(dest: String) -> Result<Value> {
    let storage = Storage::open(PathBuf::from(&dest).join(".kickdl").join("state.sqlite3"))?;
    let jobs = storage.list_jobs().await?;
    let mut jobs_json = Vec::with_capacity(jobs.len());
    for job in jobs {
        let outputs = storage.list_outputs(&job.job_id).await?;
        let mut value = json!(job);
        if let Some(obj) = value.as_object_mut() {
            obj.insert("outputs".to_string(), json!(outputs));
        }
        jobs_json.push(value);
    }
    Ok(json!({"ok": true, "command": "list", "dest": dest, "jobs": jobs_json}))
}

async fn command_cancel(dest: String, job_id: String) -> Result<Value> {
    let paths = JobPaths::new(PathBuf::from(&dest), &job_id)?;
    if !paths.job_dir.exists() {
        return Err(AppError::filesystem(format!(
            "job folder does not exist for job {job_id}"
        )));
    }
    let marker = paths.cancel_marker();
    std::fs::write(&marker, b"cancel")
        .map_err(|e| AppError::filesystem(format!("cannot write cancel marker: {e}")))?;
    Ok(json!({
        "ok": true,
        "command": "cancel",
        "job_id": job_id,
        "cancel_marker": marker.display().to_string(),
    }))
}

fn log_setup() {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .try_init();
}

#[tokio::main]
async fn main() {
    log_setup();
    let cli = Cli::parse();
    let opts = GlobalOptions {
        fixture: cli.fixture,
        fixture_base: cli.fixture_base.clone(),
        allow_loopback: cli.allow_loopback,
    };
    let result: Result<Value> = match cli.command {
        Commands::Inspect {
            source,
            quality,
            json: _,
        } => command_inspect(source, quality, &opts).await,
        Commands::Plan {
            source,
            ranges,
            full,
            quality,
            output,
            mode,
            dest,
            name,
            json: _,
        } => {
            command_plan(
                source,
                &ranges,
                full,
                quality,
                output.into(),
                mode.into(),
                dest,
                name,
                &opts,
            )
            .await
        }
        Commands::Download(args) => command_download(args, &opts).await,
        Commands::Resume(args) => match command_download(args, &opts).await {
            Ok(mut value) => {
                if let Some(obj) = value.as_object_mut() {
                    obj.insert("command".to_string(), json!("resume"));
                }
                Ok(value)
            }
            Err(err) => Err(err),
        },
        Commands::Cancel { dest, job_id } => command_cancel(dest, job_id).await,
        Commands::List { dest } => command_list(dest).await,
    };
    match result {
        Ok(value) => {
            println!(
                "{}",
                serde_json::to_string_pretty(&value).unwrap_or_else(|_| "{}".to_string())
            );
        }
        Err(err) => {
            let payload = json!({
                "ok": false,
                "error": err.to_json(),
            });
            println!(
                "{}",
                serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".to_string())
            );
            eprintln!("error: {} — {}", err.message, err.recovery);
            std::process::exit(1);
        }
    }
}

#[allow(dead_code)]
fn unused_capability_marker() -> Capability {
    Capability::ChannelLookup
}

#[allow(dead_code)]
fn unused_track_marker(_t: &Track) {}

#[allow(dead_code)]
fn unused_args_marker(_: &DownloadReport, _: &HttpClient) {}
