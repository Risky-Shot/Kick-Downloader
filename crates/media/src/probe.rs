//! FFprobe validation and FFmpeg tool discovery.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use kickdl_core::{AppError, Result};
use kickdl_hls::{Plan, PlannedSegment, SegmentProbe, TrackKind};
use serde::{Deserialize, Serialize};
use tokio::process::Command;

#[derive(Debug, Clone)]
pub struct FfmpegTools {
    pub ffmpeg: PathBuf,
    pub ffprobe: PathBuf,
}

fn bundled_tool_path(name: &str, dir: &Path) -> PathBuf {
    if cfg!(windows) {
        dir.join(format!("{name}.exe"))
    } else {
        dir.join(name)
    }
}

fn resolve_tool_in(
    env_override: Option<&std::ffi::OsStr>,
    name: &str,
    exe_dir: Option<&Path>,
) -> PathBuf {
    if let Some(path) = env_override.filter(|value| !value.is_empty()) {
        return PathBuf::from(path);
    }
    if let Some(dir) = exe_dir {
        let candidate = bundled_tool_path(name, dir);
        if candidate.is_file() {
            return candidate;
        }
    }
    PathBuf::from(name)
}

impl FfmpegTools {
    /// Find FFmpeg and FFprobe in this order: the KICKDL_FFMPEG / KICKDL_FFPROBE
    /// environment variables, the folder that holds the current executable
    /// (bundled copies), then `PATH`.
    pub fn discover() -> Self {
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|path| path.parent().map(Path::to_path_buf));
        Self {
            ffmpeg: resolve_tool_in(
                std::env::var_os("KICKDL_FFMPEG").as_deref(),
                "ffmpeg",
                exe_dir.as_deref(),
            ),
            ffprobe: resolve_tool_in(
                std::env::var_os("KICKDL_FFPROBE").as_deref(),
                "ffprobe",
                exe_dir.as_deref(),
            ),
        }
    }

    pub async fn check(&self) -> Result<()> {
        for (name, program) in [("ffmpeg", &self.ffmpeg), ("ffprobe", &self.ffprobe)] {
            let output = Command::new(program)
                .arg("-version")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .await
                .map_err(|_| {
                    AppError::media(format!(
                        "{name} was not found. Place it next to kickdl.exe, install FFmpeg, or set KICKDL_{}.",
                        name.to_ascii_uppercase()
                    ))
                })?;
            if !output.success() {
                return Err(AppError::media(format!("{name} -version failed")));
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum VideoEncoder {
    Cpu,
    Nvenc,
}

async fn run_ffprobe_json(ffprobe: &Path, args: &[&str]) -> Result<serde_json::Value> {
    let mut command = Command::new(ffprobe);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let output = command
        .output()
        .await
        .map_err(|e| AppError::media(format!("cannot run ffprobe: {e}")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(AppError::media(format!(
            "ffprobe failed: {}",
            stderr.lines().last().unwrap_or("unknown error")
        )));
    }
    serde_json::from_slice(&output.stdout)
        .map_err(|e| AppError::media(format!("ffprobe returned invalid JSON: {e}")))
}

fn parse_duration_us(value: &serde_json::Value) -> Option<u64> {
    let duration = value.get("duration")?.as_str()?.parse::<f64>().ok()?;
    if !duration.is_finite() || duration < 0.0 {
        return None;
    }
    let micros = (duration * 1_000_000.0).round();
    if micros < 0.0 || micros > u64::MAX as f64 {
        None
    } else {
        Some(micros as u64)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct MediaInfo {
    pub duration_us: u64,
    pub has_video: bool,
    pub has_audio: bool,
    pub video_codec: Option<String>,
    pub audio_codec: Option<String>,
    pub width: Option<u64>,
    pub height: Option<u64>,
    pub video_frame_duration_us: u64,
    pub audio_frame_duration_us: u64,
}

pub async fn probe_media(ffprobe: &Path, path: &Path) -> Result<MediaInfo> {
    let path_str = path.to_string_lossy().to_string();
    let allow_ext = "ALL";
    let json = run_ffprobe_json(
        ffprobe,
        &[
            "-v",
            "error",
            "-allowed_extensions",
            allow_ext,
            "-protocol_whitelist",
            "file,crypto,data",
            "-print_format",
            "json",
            "-show_format",
            "-show_streams",
            &path_str,
        ],
    )
    .await?;
    let streams = json
        .get("streams")
        .and_then(|s| s.as_array())
        .cloned()
        .unwrap_or_default();
    let mut has_video = false;
    let mut has_audio = false;
    let mut video_codec = None;
    let mut audio_codec = None;
    let mut width = None;
    let mut height = None;
    let mut video_frame_duration_us = 40_000u64;
    let mut audio_frame_duration_us = 23_220u64;
    for stream in &streams {
        let codec_type = stream.get("codec_type").and_then(|v| v.as_str());
        match codec_type {
            Some("video") => {
                has_video = true;
                video_codec = stream
                    .get("codec_name")
                    .and_then(|v| v.as_str())
                    .map(str::to_string);
                width = stream.get("width").and_then(|v| v.as_u64());
                height = stream.get("height").and_then(|v| v.as_u64());
                if let Some(rate) = stream
                    .get("avg_frame_rate")
                    .or_else(|| stream.get("r_frame_rate"))
                    .and_then(|v| v.as_str())
                {
                    if let Some((num, den)) = rate.split_once('/') {
                        if let (Ok(n), Ok(d)) = (num.parse::<f64>(), den.parse::<f64>()) {
                            if n > 0.0 && d > 0.0 {
                                video_frame_duration_us = ((d / n) * 1_000_000.0).round() as u64;
                            }
                        }
                    }
                }
            }
            Some("audio") => {
                has_audio = true;
                audio_codec = stream
                    .get("codec_name")
                    .and_then(|v| v.as_str())
                    .map(str::to_string);
                if let Some(rate) = stream.get("sample_rate").and_then(|v| v.as_str()) {
                    if let Ok(sr) = rate.parse::<u64>() {
                        if sr > 0 {
                            audio_frame_duration_us = (1_024_000_000u64 / sr).max(1);
                        }
                    }
                }
            }
            _ => {}
        }
    }
    let duration_us = json
        .get("format")
        .and_then(parse_duration_us)
        .or_else(|| streams.iter().filter_map(parse_duration_us).max())
        .unwrap_or(0);
    Ok(MediaInfo {
        duration_us,
        has_video,
        has_audio,
        video_codec,
        audio_codec,
        width,
        height,
        video_frame_duration_us,
        audio_frame_duration_us,
    })
}

pub async fn probe_duration_us(ffprobe: &Path, path: &Path) -> Result<u64> {
    Ok(probe_media(ffprobe, path).await?.duration_us)
}

/// True when the first video packet of the local file is a keyframe. Audio
/// only files are treated as decodable starts.
pub async fn probe_segment_decodable(ffprobe: &Path, path: &Path) -> Result<bool> {
    let mut command = Command::new(ffprobe);
    command
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-read_intervals",
            "%+#1",
            "-show_entries",
            "packet=flags",
            "-of",
            "csv=p=0",
        ])
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let output = command
        .output()
        .await
        .map_err(|e| AppError::media(format!("cannot run ffprobe: {e}")))?;
    if !output.status.success() {
        return Err(AppError::media(format!(
            "cannot inspect local segment {}",
            path.display()
        )));
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let first = text.lines().find(|l| !l.trim().is_empty());
    match first {
        Some(flags) => Ok(flags.contains('K')),
        None => Ok(true),
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ValidationReport {
    pub duration_us: u64,
    pub expected_duration_us: Option<u64>,
    pub has_video: bool,
    pub has_audio: bool,
    pub video_codec: Option<String>,
    pub audio_codec: Option<String>,
    pub video_dts_monotonic: bool,
    pub audio_dts_monotonic: bool,
    pub tolerance_us: u64,
}

impl ValidationReport {
    pub fn failure_reason(&self) -> Option<String> {
        if !self.has_video {
            return Some("no video stream".to_string());
        }
        if !self.video_dts_monotonic {
            return Some("video decode timestamps are not monotonic".to_string());
        }
        if self.has_audio && !self.audio_dts_monotonic {
            return Some("audio decode timestamps are not monotonic".to_string());
        }
        if let Some(expected) = self.expected_duration_us {
            let diff = self.duration_us.abs_diff(expected);
            if diff > self.tolerance_us {
                return Some(format!(
                    "duration {} us differs from expected {} us by more than {} us",
                    self.duration_us, expected, self.tolerance_us
                ));
            }
        }
        None
    }
}

async fn stream_dts_monotonic(ffprobe: &Path, path: &Path, stream: &str) -> Result<bool> {
    let mut command = Command::new(ffprobe);
    command
        .args([
            "-v",
            "error",
            "-select_streams",
            stream,
            "-show_entries",
            "packet=dts_time",
            "-of",
            "csv=p=0",
        ])
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let output = command
        .output()
        .await
        .map_err(|e| AppError::media(format!("cannot run ffprobe: {e}")))?;
    if !output.status.success() {
        return Err(AppError::media("ffprobe packet inspection failed"));
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let mut previous: Option<f64> = None;
    for line in text.lines() {
        let value = line.trim().trim_end_matches(',');
        if value.is_empty() || value == "N/A" {
            continue;
        }
        if let Ok(dts) = value.parse::<f64>() {
            if let Some(prev) = previous {
                if dts + 1e-6 < prev {
                    return Ok(false);
                }
            }
            previous = Some(dts);
        }
    }
    Ok(true)
}

/// Validate an exported file: stream presence, duration tolerance and
/// monotonic decode timestamps.
pub async fn validate_output(
    ffprobe: &Path,
    path: &Path,
    expected_duration_us: u64,
    expected: Option<u64>,
) -> Result<ValidationReport> {
    let info = probe_media(ffprobe, path).await?;
    let video_dts_monotonic = if info.has_video {
        stream_dts_monotonic(ffprobe, path, "v:0").await?
    } else {
        false
    };
    let audio_dts_monotonic = if info.has_audio {
        stream_dts_monotonic(ffprobe, path, "a:0").await?
    } else {
        true
    };
    let tolerance_us = (info.video_frame_duration_us * 2)
        .max(info.audio_frame_duration_us * 2)
        .max(100_000);
    let _ = expected_duration_us;
    Ok(ValidationReport {
        duration_us: info.duration_us,
        expected_duration_us: expected,
        has_video: info.has_video,
        has_audio: info.has_audio,
        video_codec: info.video_codec,
        audio_codec: info.audio_codec,
        video_dts_monotonic,
        audio_dts_monotonic,
        tolerance_us,
    })
}

/// Detect a usable NVENC encoder by trial encode; fall back to CPU.
pub async fn detect_video_encoder(ffmpeg: &Path) -> VideoEncoder {
    let status = Command::new(ffmpeg)
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=c=black:s=64x64:d=0.1",
            "-frames:v",
            "3",
            "-c:v",
            "h264_nvenc",
            "-f",
            "null",
            "-",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .await;
    match status {
        Ok(s) if s.success() => VideoEncoder::Nvenc,
        _ => VideoEncoder::Cpu,
    }
}

/// Blocking-free bridge: resolve dependencies using a precomputed decodability
/// map. Callers probe the selected segments first, then pass the result here.
pub struct MapProbe<'a> {
    pub decodable: &'a HashMap<String, bool>,
}

impl SegmentProbe for MapProbe<'_> {
    fn is_decodable_start(
        &self,
        _range_index: usize,
        _track: TrackKind,
        segment: &PlannedSegment,
    ) -> Result<bool> {
        Ok(*self
            .decodable
            .get(&segment.key.cache_key())
            .unwrap_or(&true))
    }
}

/// Plan helper: returns the first planned segment of each range track for
/// probing.
pub fn first_segments(plan: &Plan) -> Vec<(usize, TrackKind, PlannedSegment)> {
    let mut out = Vec::new();
    for (range_index, range) in plan.ranges.iter().enumerate() {
        for track in &range.tracks {
            if let Some(first) = track.segments.first() {
                out.push((range_index, track.track, first.clone()));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_resolution_prefers_env_then_bundled_then_path() {
        let dir = std::env::temp_dir().join(format!("kickdl-tools-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let bundled = bundled_tool_path("ffmpeg", &dir);
        std::fs::write(&bundled, b"").unwrap();
        let env = std::ffi::OsString::from("/custom/ffmpeg");
        assert_eq!(
            resolve_tool_in(Some(env.as_os_str()), "ffmpeg", Some(&dir)),
            PathBuf::from("/custom/ffmpeg")
        );
        assert_eq!(
            resolve_tool_in(Some(std::ffi::OsStr::new("")), "ffmpeg", Some(&dir)),
            bundled
        );
        assert_eq!(
            resolve_tool_in(None, "ffprobe", Some(&dir)),
            PathBuf::from("ffprobe")
        );
        assert_eq!(
            resolve_tool_in(None, "ffmpeg", None),
            PathBuf::from("ffmpeg")
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
