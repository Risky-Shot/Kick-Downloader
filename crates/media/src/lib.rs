//! Local manifests, FFmpeg export and FFprobe validation.
//!
//! FFmpeg and FFprobe receive only verified local files. Arguments are passed
//! directly as an argument vector, never through a shell.

pub mod manifest;
pub mod probe;

use std::path::{Path, PathBuf};
use std::process::Stdio;

use kickdl_core::{format_time_us, AppError, OutputMode, Result, TrimMode};
use kickdl_hls::{Plan, RangeTrackPlan, TrackKind};
use serde::{Deserialize, Serialize};
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

pub use manifest::{write_local_manifests, ManifestSet};
pub use probe::{
    detect_video_encoder, probe_duration_us, probe_media, probe_segment_decodable, FfmpegTools,
    MediaInfo, ValidationReport, VideoEncoder,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportedFile {
    pub output_id: String,
    pub range_id: Option<String>,
    pub path: String,
    pub duration_us: u64,
    pub size: u64,
    pub sha256: String,
    pub effective_bounds_us: Option<(u64, u64)>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ExportReport {
    pub files: Vec<ExportedFile>,
    pub encoder: String,
    pub warnings: Vec<String>,
}

pub struct ExportRequest<'a> {
    pub plan: &'a Plan,
    pub manifests: &'a [ManifestSet],
    pub destination: &'a Path,
    pub temp_dir: &'a Path,
    pub output: OutputMode,
    pub mode: TrimMode,
    pub base_name: Option<&'a str>,
    pub tools: &'a FfmpegTools,
    pub encoder: VideoEncoder,
    pub cancel: CancellationToken,
}

fn find_manifest<'a>(
    manifests: &'a [ManifestSet],
    range_id: &str,
    track: TrackKind,
) -> Option<&'a ManifestSet> {
    manifests
        .iter()
        .find(|m| m.range_id == range_id && m.track == track)
}

async fn run_tool(program: &Path, args: &[String], cancel: &CancellationToken) -> Result<()> {
    let child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| {
            AppError::media(format!(
                "cannot start {}: {e}",
                program.file_name().unwrap_or_default().to_string_lossy()
            ))
        })?;
    let output_fut = child.wait_with_output();
    let result = tokio::select! {
        _ = cancel.cancelled() => {
            // Dropping wait_with_output drops the child. kill_on_drop stops it.
            return Err(AppError::cancelled());
        }
        output = output_fut => output,
    };
    let output = result.map_err(|e| AppError::media(format!("media tool failed: {e}")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let tail: String = stderr
            .lines()
            .rev()
            .take(8)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect::<Vec<_>>()
            .join(" | ");
        return Err(AppError::media(format!(
            "media tool exited with {:?}: {tail}",
            output.status.code()
        )));
    }
    Ok(())
}

fn secs(us: u64) -> String {
    format!("{}.{:06}", us / 1_000_000, us % 1_000_000)
}

fn local_manifest_args(path: &Path) -> Vec<String> {
    vec![
        "-hide_banner".to_string(),
        "-nostdin".to_string(),
        "-y".to_string(),
        "-allowed_extensions".to_string(),
        "ALL".to_string(),
        "-protocol_whitelist".to_string(),
        "file,crypto,data".to_string(),
        "-i".to_string(),
        path.to_string_lossy().to_string(),
    ]
}

struct PlannerView<'a> {
    range_plan: &'a kickdl_hls::RangePlan,
    video_manifest: &'a ManifestSet,
    audio_manifest: Option<&'a ManifestSet>,
}

fn collect_views<'a>(plan: &'a Plan, manifests: &'a [ManifestSet]) -> Result<Vec<PlannerView<'a>>> {
    let mut views = Vec::new();
    for range_plan in &plan.ranges {
        let video_manifest = find_manifest(manifests, &range_plan.range.id, TrackKind::Video)
            .ok_or_else(|| AppError::media("missing local video manifest"))?;
        let audio_manifest = range_plan
            .tracks
            .iter()
            .find(|t| t.track == TrackKind::Audio)
            .map(|_| {
                find_manifest(manifests, &range_plan.range.id, TrackKind::Audio)
                    .ok_or_else(|| AppError::media("missing local audio manifest"))
            })
            .transpose()?;
        views.push(PlannerView {
            range_plan,
            video_manifest,
            audio_manifest,
        });
    }
    Ok(views)
}

fn track_plan(range: &kickdl_hls::RangePlan, kind: TrackKind) -> Option<&RangeTrackPlan> {
    range.tracks.iter().find(|t| t.track == kind)
}

fn ffmpeg_base_args() -> Vec<String> {
    vec![
        "-hide_banner".to_string(),
        "-nostdin".to_string(),
        "-y".to_string(),
    ]
}

fn encoder_args(encoder: VideoEncoder) -> Vec<String> {
    match encoder {
        VideoEncoder::Nvenc => vec![
            "-c:v".into(),
            "h264_nvenc".into(),
            "-preset".into(),
            "p4".into(),
            "-cq".into(),
            "23".into(),
            "-pix_fmt".into(),
            "yuv420p".into(),
        ],
        VideoEncoder::Cpu => vec![
            "-c:v".into(),
            "libx264".into(),
            "-preset".into(),
            "ultrafast".into(),
            "-crf".into(),
            "23".into(),
            "-pix_fmt".into(),
            "yuv420p".into(),
        ],
    }
}

/// Build the accurate filter graph and arguments for one output (separate
/// range or merged ranges).
fn build_accurate_args(
    views: &[&PlannerView<'_>],
    has_audio: bool,
    encoder: VideoEncoder,
    output_path: &Path,
) -> Vec<String> {
    let mut args = ffmpeg_base_args();
    // Inputs: per view, one video input, and one audio input if separate.
    for view in views {
        args.extend(local_manifest_args(&view.video_manifest.path));
        if let Some(audio) = view.audio_manifest {
            args.extend(local_manifest_args(&audio.path));
        }
    }
    let mut filters: Vec<String> = Vec::new();
    let mut pairs: Vec<(String, Option<String>)> = Vec::new();
    let mut input_index = 0usize;
    for (i, view) in views.iter().enumerate() {
        let video_track = track_plan(view.range_plan, TrackKind::Video)
            .or_else(|| view.range_plan.tracks.first())
            .expect("range has at least one track");
        let v_start = video_track.front_trim_us;
        let v_end = video_track
            .selection_duration_us
            .saturating_sub(video_track.tail_trim_us);
        let v_label = format!("v{i}");
        filters.push(format!(
            "[{input_index}:v]trim=start={}:end={},setpts=PTS-STARTPTS[{v_label}]",
            secs(v_start),
            secs(v_end)
        ));
        let audio_source_index = if view.audio_manifest.is_some() {
            input_index + 1
        } else {
            input_index
        };
        let a_label = if has_audio {
            let audio_track = if view.audio_manifest.is_some() {
                track_plan(view.range_plan, TrackKind::Audio).unwrap_or(video_track)
            } else {
                video_track
            };
            let a_start = audio_track.front_trim_us;
            let a_end = audio_track
                .selection_duration_us
                .saturating_sub(audio_track.tail_trim_us);
            filters.push(format!(
                "[{audio_source_index}:a]atrim=start={}:end={},asetpts=PTS-STARTPTS[a{i}]",
                secs(a_start),
                secs(a_end)
            ));
            Some(format!("a{i}"))
        } else {
            None
        };
        pairs.push((v_label, a_label));
        input_index += if view.audio_manifest.is_some() { 2 } else { 1 };
    }
    let (v_out, a_out) = if pairs.len() == 1 {
        (pairs[0].0.clone(), pairs[0].1.clone())
    } else if has_audio {
        let concat_inputs: Vec<String> = pairs
            .iter()
            .flat_map(|(v, a)| vec![format!("[{v}]"), format!("[{}]", a.clone().unwrap())])
            .collect();
        filters.push(format!(
            "{}concat=n={}:v=1:a=1[vout][aout]",
            concat_inputs.join(""),
            pairs.len()
        ));
        ("vout".to_string(), Some("aout".to_string()))
    } else {
        let concat_inputs: Vec<String> = pairs.iter().map(|(v, _)| format!("[{v}]")).collect();
        filters.push(format!(
            "{}concat=n={}:v=1:a=0[vout]",
            concat_inputs.join(""),
            pairs.len()
        ));
        ("vout".to_string(), None)
    };
    args.push("-filter_complex".to_string());
    args.push(filters.join(";"));
    args.push("-map".to_string());
    args.push(format!("[{v_out}]"));
    if let Some(a) = a_out {
        args.push("-map".to_string());
        args.push(format!("[{a}]"));
        args.push("-c:a".to_string());
        args.push("aac".to_string());
        args.push("-b:a".to_string());
        args.push("128k".to_string());
        args.push("-aac_coder".to_string());
        args.push("fast".to_string());
    }
    args.extend(encoder_args(encoder));
    args.push("-movflags".to_string());
    args.push("+faststart".to_string());
    args.push("-f".to_string());
    args.push("mp4".to_string());
    args.push(output_path.to_string_lossy().to_string());
    args
}

async fn run_fast_range(
    tools: &FfmpegTools,
    view: &PlannerView<'_>,
    temp_dir: &Path,
    tag: &str,
    cancel: &CancellationToken,
) -> Result<PathBuf> {
    // Produce an intermediate MPEG-TS with stream copy.
    let ts_path = temp_dir.join(format!("fast-{tag}.ts"));
    let track = view
        .range_plan
        .tracks
        .iter()
        .find(|t| t.track == TrackKind::Video)
        .ok_or_else(|| AppError::media("range has no video track"))?;
    let start = track.front_trim_us;
    let duration = view.range_plan.range.duration_us();
    let mut args = ffmpeg_base_args();
    args.extend(local_manifest_args(&view.video_manifest.path));
    if let Some(audio) = view.audio_manifest {
        args.extend(local_manifest_args(&audio.path));
    }
    // Use output seeking: HLS input seeking ignores the offset and copies
    // too much. Output seeking drops packets before the requested start and
    // keeps copying from the next decodable boundary.
    if start > 0 {
        args.push("-ss".into());
        args.push(secs(start));
    }
    if view.audio_manifest.is_some() {
        args.push("-map".into());
        args.push("0:v:0".into());
        args.push("-map".into());
        args.push("1:a:0".into());
    }
    args.push("-t".into());
    args.push(secs(duration));
    args.push("-c".into());
    args.push("copy".into());
    args.push("-f".into());
    args.push("mpegts".into());
    args.push(ts_path.to_string_lossy().to_string());
    run_tool(&tools.ffmpeg, &args, cancel).await?;
    Ok(ts_path)
}

async fn remux_fast(
    tools: &FfmpegTools,
    inputs: &[PathBuf],
    merged: bool,
    temp_dir: &Path,
    tag: &str,
    output_path: &Path,
    cancel: &CancellationToken,
) -> Result<()> {
    let mut args = ffmpeg_base_args();
    let list_path = temp_dir.join(format!("fast-{tag}.txt"));
    if merged {
        if inputs.len() == 1 {
            args.push("-i".into());
            args.push(inputs[0].to_string_lossy().to_string());
        } else {
            let mut list = String::new();
            for input in inputs {
                let path = input
                    .to_string_lossy()
                    .replace('\\', "/")
                    .replace('\'', "'\\''");
                list.push_str(&format!("file '{}'\n", path));
            }
            std::fs::write(&list_path, list)
                .map_err(|e| AppError::filesystem(format!("cannot write concat list: {e}")))?;
            args.push("-f".into());
            args.push("concat".into());
            args.push("-safe".into());
            args.push("0".into());
            args.push("-i".into());
            args.push(list_path.to_string_lossy().to_string());
        }
    } else {
        args.push("-i".into());
        args.push(inputs[0].to_string_lossy().to_string());
    }
    args.push("-c".into());
    args.push("copy".into());
    args.push("-bsf:a".into());
    args.push("aac_adtstoasc".into());
    args.push("-movflags".into());
    args.push("+faststart".into());
    args.push("-f".into());
    args.push("mp4".into());
    args.push(output_path.to_string_lossy().to_string());
    run_tool(&tools.ffmpeg, &args, cancel).await
}

/// Publish a temporary file with no overwrite. Returns the final path.
pub fn publish_no_clobber(temp: &Path, destination: &Path, base: &str) -> Result<PathBuf> {
    std::fs::create_dir_all(destination)
        .map_err(|e| AppError::filesystem(format!("cannot create destination: {e}")))?;
    let base = sanitize_filename(base);
    for n in 0..10_000u32 {
        let name = if n == 0 {
            format!("{base}.mp4")
        } else {
            format!("{base} ({n}).mp4")
        };
        let candidate = destination.join(&name);
        if candidate.exists() {
            continue;
        }
        // hard_link fails if the destination exists, giving atomic no-clobber.
        match std::fs::hard_link(temp, &candidate) {
            Ok(()) => {
                let _ = std::fs::remove_file(temp);
                return Ok(candidate);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(_) => {
                if candidate.exists() {
                    continue;
                }
                match std::fs::rename(temp, &candidate) {
                    Ok(()) => return Ok(candidate),
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                    Err(e) => {
                        return Err(AppError::filesystem(format!(
                            "cannot publish output {}: {e}",
                            candidate.display()
                        )))
                    }
                }
            }
        }
    }
    Err(AppError::filesystem(
        "could not find a free output filename",
    ))
}

/// Sanitize Windows filenames: reject reserved names and traversal.
pub fn sanitize_filename(input: &str) -> String {
    const RESERVED: &[&str] = &[
        "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
        "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
    ];
    let mut out = String::new();
    for ch in input.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | ' ' | '.') {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    let trimmed: String = out
        .trim()
        .trim_matches('.')
        .replace("..", "_")
        .chars()
        .collect();
    let mut result = if trimmed.is_empty() {
        "export".to_string()
    } else {
        trimmed
    };
    let stem_upper = result
        .split('.')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_uppercase();
    if RESERVED.contains(&stem_upper.as_str()) {
        result = format!("_{result}");
    }
    result
}

fn output_name(base_name: Option<&str>, merged: bool, range_id: Option<&str>) -> String {
    let base = sanitize_filename(base_name.unwrap_or("export"));
    if merged {
        base
    } else {
        let id = sanitize_filename(range_id.unwrap_or("range"));
        format!("{base}-{id}")
    }
}

async fn hash_and_size(path: &Path) -> Result<(u64, String)> {
    use sha2::{Digest, Sha256};
    let bytes = tokio::fs::read(path)
        .await
        .map_err(|e| AppError::filesystem(format!("cannot read output: {e}")))?;
    let mut hasher = Sha256::new();
    hasher.update(&bytes);
    Ok((bytes.len() as u64, hex::encode(hasher.finalize())))
}

/// Export one separate file per range or one merged file using accurate
/// trimming or fast stream copy.
pub async fn export_plan(req: ExportRequest<'_>) -> Result<ExportReport> {
    tokio::fs::create_dir_all(req.temp_dir)
        .await
        .map_err(|e| AppError::filesystem(format!("cannot create temp folder: {e}")))?;
    let views = collect_views(req.plan, req.manifests)?;
    if views.is_empty() {
        return Err(AppError::media("plan has no ranges to export"));
    }
    let mut warnings = Vec::new();
    let force_fast = req.plan.full || req.mode == TrimMode::Fast;
    let info = probe_media(&req.tools.ffprobe, &req.manifests[0].path).await?;
    let has_audio = info.has_audio || views.iter().any(|v| v.audio_manifest.is_some());

    let mut files = Vec::new();
    let run_tag = format!(
        "{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    );

    let groups: Vec<(String, Option<String>, Vec<&PlannerView<'_>>)> = match req.output {
        OutputMode::Separate => views
            .iter()
            .map(|v| {
                (
                    format!("range-{}", sanitize_filename(&v.range_plan.range.id)),
                    Some(v.range_plan.range.id.clone()),
                    vec![v],
                )
            })
            .collect(),
        OutputMode::Merged => vec![("merged".to_string(), None, views.iter().collect())],
    };

    for (group_tag, range_id, group_views) in groups {
        let merged = group_views.len() > 1 || req.output == OutputMode::Merged;
        let expected_duration_us: u64 = group_views
            .iter()
            .map(|v| v.range_plan.range.duration_us())
            .try_fold(0u64, |acc, v| acc.checked_add(v))
            .ok_or_else(|| AppError::timeline("export duration overflow"))?;
        let temp_output = req.temp_dir.join(format!("out-{run_tag}-{group_tag}.mp4"));
        let mut effective_bounds = None;

        if force_fast {
            if req.plan.full && group_views.len() == 1 {
                // Full job: stream copy directly from the local manifest.
                let view = group_views[0];
                let ts_path = req.temp_dir.join(format!("fast-full-{run_tag}.ts"));
                let mut args = ffmpeg_base_args();
                args.extend(local_manifest_args(&view.video_manifest.path));
                if let Some(audio) = view.audio_manifest {
                    args.extend(local_manifest_args(&audio.path));
                    args.push("-map".into());
                    args.push("0:v:0".into());
                    args.push("-map".into());
                    args.push("1:a:0".into());
                }
                args.push("-c".into());
                args.push("copy".into());
                args.push("-f".into());
                args.push("mpegts".into());
                args.push(ts_path.to_string_lossy().to_string());
                run_tool(&req.tools.ffmpeg, &args, &req.cancel).await?;
                remux_fast(
                    req.tools,
                    std::slice::from_ref(&ts_path),
                    false,
                    req.temp_dir,
                    &format!("full-{run_tag}"),
                    &temp_output,
                    &req.cancel,
                )
                .await?;
                effective_bounds = Some((0, expected_duration_us));
            } else {
                let mut fast_inputs = Vec::new();
                for (i, view) in group_views.iter().enumerate() {
                    let ts = run_fast_range(
                        req.tools,
                        view,
                        req.temp_dir,
                        &format!("{run_tag}-{group_tag}-{i}"),
                        &req.cancel,
                    )
                    .await?;
                    fast_inputs.push(ts);
                }
                let actual = if !merged {
                    probe_duration_us(&req.tools.ffprobe, &fast_inputs[0]).await?
                } else {
                    let mut total = 0u64;
                    for ts in &fast_inputs {
                        total =
                            total.saturating_add(probe_duration_us(&req.tools.ffprobe, ts).await?);
                    }
                    total
                };
                let requested = expected_duration_us;
                if actual > requested.saturating_add(50_000) {
                    warnings.push(format!(
                        "fast mode may include extra material: requested {}, effective {}",
                        format_time_us(requested),
                        format_time_us(actual)
                    ));
                } else {
                    warnings.push(format!(
                        "fast mode copies from a decodable boundary; effective duration {} (requested {})",
                        format_time_us(actual),
                        format_time_us(requested)
                    ));
                }
                effective_bounds = Some((0, actual));
                remux_fast(
                    req.tools,
                    &fast_inputs,
                    merged,
                    req.temp_dir,
                    &format!("{run_tag}-{group_tag}"),
                    &temp_output,
                    &req.cancel,
                )
                .await?;
            }
        } else {
            let args = build_accurate_args(&group_views, has_audio, req.encoder, &temp_output);
            run_tool(&req.tools.ffmpeg, &args, &req.cancel).await?;
        }

        // Validate before publishing.
        // Fast range jobs copy from a decodable boundary, so the effective
        // duration can differ from the requested duration. The difference is
        // reported as a warning; stream and timestamp checks still apply.
        let expected_for_validation = if force_fast && !req.plan.full {
            None
        } else {
            Some(expected_duration_us)
        };
        let validation = probe::validate_output(
            &req.tools.ffprobe,
            &temp_output,
            expected_duration_us,
            expected_for_validation,
        )
        .await?;
        if let Some(reason) = validation.failure_reason() {
            return Err(AppError::media(format!(
                "exported file failed validation: {reason}"
            )));
        }
        if validation.duration_us == 0 {
            return Err(AppError::media("exported file has zero duration"));
        }
        let name = output_name(
            req.base_name,
            req.output == OutputMode::Merged,
            range_id.as_deref(),
        );
        let final_path = publish_no_clobber(&temp_output, req.destination, &name)?;
        let (size, sha256) = hash_and_size(&final_path).await?;
        files.push(ExportedFile {
            output_id: range_id
                .clone()
                .map(|id| format!("range-{id}"))
                .unwrap_or_else(|| "merged".to_string()),
            range_id,
            path: final_path.to_string_lossy().to_string(),
            duration_us: validation.duration_us,
            size,
            sha256,
            effective_bounds_us: effective_bounds,
        });
    }

    Ok(ExportReport {
        files,
        encoder: match req.encoder {
            VideoEncoder::Nvenc => "h264_nvenc".to_string(),
            VideoEncoder::Cpu => "libx264".to_string(),
        },
        warnings,
    })
}

/// Export a local media file (local import). Supports full copy and accurate
/// multi-range trim/merge.
pub struct LocalExportRequest<'a> {
    pub input: &'a Path,
    pub ranges: &'a [kickdl_core::TimeRange],
    pub full: bool,
    pub output: OutputMode,
    pub destination: &'a Path,
    pub temp_dir: &'a Path,
    pub base_name: Option<&'a str>,
    pub tools: &'a FfmpegTools,
    pub encoder: VideoEncoder,
    pub cancel: CancellationToken,
}

pub async fn export_local(req: LocalExportRequest<'_>) -> Result<ExportReport> {
    tokio::fs::create_dir_all(req.temp_dir)
        .await
        .map_err(|e| AppError::filesystem(format!("cannot create temp folder: {e}")))?;
    let info = probe_media(&req.tools.ffprobe, req.input).await?;
    if info.duration_us == 0 {
        return Err(AppError::media("local input has zero duration"));
    }
    if !req.full && req.ranges.is_empty() {
        return Err(AppError::invalid_request(
            "set full=true or give at least one range",
        ));
    }
    if req.full && !req.ranges.is_empty() {
        return Err(AppError::invalid_request(
            "full and ranges cannot both be set",
        ));
    }
    let range_list: Vec<kickdl_core::TimeRange> = if req.full {
        vec![kickdl_core::TimeRange::new("full", 0, info.duration_us)]
    } else {
        req.ranges.to_vec()
    };
    let mut seen = std::collections::HashSet::new();
    for r in &range_list {
        if r.start_us >= r.end_us || r.end_us > info.duration_us {
            return Err(AppError::invalid_range(format!(
                "range '{}' is outside the local file duration {}",
                r.id,
                format_time_us(info.duration_us)
            )));
        }
        if !seen.insert(r.id.clone()) {
            return Err(AppError::duplicate_range_id(&r.id));
        }
    }
    let run_tag = format!(
        "{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    );
    let groups: Vec<Vec<&kickdl_core::TimeRange>> = match req.output {
        OutputMode::Separate => range_list.iter().map(|r| vec![r]).collect(),
        OutputMode::Merged => vec![range_list.iter().collect()],
    };
    let mut files = Vec::new();
    let mut warnings = Vec::new();
    for (gi, group) in groups.iter().enumerate() {
        let merged = req.output == OutputMode::Merged;
        let expected: u64 = group
            .iter()
            .map(|r| r.duration_us())
            .try_fold(0u64, |acc, v| acc.checked_add(v))
            .ok_or_else(|| AppError::timeline("export duration overflow"))?;
        let temp_output = req.temp_dir.join(format!("local-{run_tag}-{gi}.mp4"));
        let mut args = ffmpeg_base_args();
        if req.full {
            args.push("-i".into());
            args.push(req.input.to_string_lossy().to_string());
            args.push("-map".into());
            args.push("0:v:0".into());
            if info.has_audio {
                args.push("-map".into());
                args.push("0:a:0".into());
            }
            args.push("-c".into());
            args.push("copy".into());
            args.push("-movflags".into());
            args.push("+faststart".into());
            args.push("-f".into());
            args.push("mp4".into());
            args.push(temp_output.to_string_lossy().to_string());
            warnings.push("full local job uses stream copy".to_string());
        } else {
            for _ in group {
                args.push("-i".into());
                args.push(req.input.to_string_lossy().to_string());
            }
            let mut filters = Vec::new();
            for (i, range) in group.iter().enumerate() {
                filters.push(format!(
                    "[{i}:v]trim=start={}:end={},setpts=PTS-STARTPTS[v{i}]",
                    secs(range.start_us),
                    secs(range.end_us)
                ));
                if info.has_audio {
                    filters.push(format!(
                        "[{i}:a]atrim=start={}:end={},asetpts=PTS-STARTPTS[a{i}]",
                        secs(range.start_us),
                        secs(range.end_us)
                    ));
                }
            }
            let (v_out, a_out) = if group.len() == 1 {
                ("v0".to_string(), info.has_audio.then(|| "a0".to_string()))
            } else if info.has_audio {
                let inputs: Vec<String> = (0..group.len())
                    .flat_map(|i| vec![format!("[v{i}]"), format!("[a{i}]")])
                    .collect();
                filters.push(format!(
                    "{}concat=n={}:v=1:a=1[vout][aout]",
                    inputs.join(""),
                    group.len()
                ));
                ("vout".to_string(), Some("aout".to_string()))
            } else {
                let inputs: Vec<String> = (0..group.len()).map(|i| format!("[v{i}]")).collect();
                filters.push(format!(
                    "{}concat=n={}:v=1:a=0[vout]",
                    inputs.join(""),
                    group.len()
                ));
                ("vout".to_string(), None)
            };
            args.push("-filter_complex".into());
            args.push(filters.join(";"));
            args.push("-map".into());
            args.push(format!("[{v_out}]"));
            if let Some(a) = a_out {
                args.push("-map".into());
                args.push(format!("[{a}]"));
                args.push("-c:a".into());
                args.push("aac".into());
                args.push("-b:a".into());
                args.push("128k".into());
            }
            args.extend(encoder_args(req.encoder));
            args.push("-movflags".into());
            args.push("+faststart".into());
            args.push("-f".into());
            args.push("mp4".into());
            args.push(temp_output.to_string_lossy().to_string());
        }
        run_tool(&req.tools.ffmpeg, &args, &req.cancel).await?;
        let validation =
            probe::validate_output(&req.tools.ffprobe, &temp_output, expected, Some(expected))
                .await?;
        if let Some(reason) = validation.failure_reason() {
            return Err(AppError::media(format!(
                "exported file failed validation: {reason}"
            )));
        }
        let range_id = if merged {
            None
        } else {
            Some(group[0].id.clone())
        };
        let name = output_name(req.base_name, merged, range_id.as_deref());
        let final_path = publish_no_clobber(&temp_output, req.destination, &name)?;
        let (size, sha256) = hash_and_size(&final_path).await?;
        files.push(ExportedFile {
            output_id: range_id
                .clone()
                .map(|id| format!("range-{id}"))
                .unwrap_or_else(|| "local".to_string()),
            range_id,
            path: final_path.to_string_lossy().to_string(),
            duration_us: validation.duration_us,
            size,
            sha256,
            effective_bounds_us: if req.full { Some((0, expected)) } else { None },
        });
    }
    Ok(ExportReport {
        files,
        encoder: match req.encoder {
            VideoEncoder::Nvenc => "h264_nvenc".to_string(),
            VideoEncoder::Cpu => "libx264".to_string(),
        },
        warnings,
    })
}

/// Returns true when no audio stream is present in the local video manifest.
pub async fn manifest_has_audio(tools: &FfmpegTools, manifests: &[ManifestSet]) -> Result<bool> {
    for m in manifests {
        let info = probe_media(&tools.ffprobe, &m.path).await?;
        if info.has_audio {
            return Ok(true);
        }
    }
    Ok(false)
}
