//! S7 media integration: real fMP4 segments with initialization maps,
//! separate audio playlist, variable audio durations and a discontinuity tag.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use kickdl_core::{OutputMode, TimeRange, TrimMode};
use kickdl_hls::{
    build_plan, parse_master_playlist, parse_media_playlist, select_variant, PlanInputs, TrackKind,
};
use kickdl_media::probe::probe_media;
use kickdl_media::{export_plan, write_local_manifests, ExportRequest, FfmpegTools, VideoEncoder};
use tokio_util::sync::CancellationToken;

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("kickdl-media-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn file_url(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    if text.starts_with('/') {
        format!("file://{text}")
    } else {
        format!("file:///{text}")
    }
}

fn url_to_path(url: &str) -> PathBuf {
    let stripped = url.strip_prefix("file://").unwrap_or(url);
    let stripped = stripped.trim_start_matches('/');
    // Windows drive path: C:/... must keep the drive letter.
    let bytes = stripped.as_bytes();
    if bytes.len() >= 2 && bytes[1] == b':' {
        PathBuf::from(stripped)
    } else {
        PathBuf::from(format!("/{stripped}"))
    }
}

fn generate_fmp4_separate_audio(dir: &Path) {
    std::fs::create_dir_all(dir.join("vs0")).unwrap();
    std::fs::create_dir_all(dir.join("vs1")).unwrap();
    let status = Command::new("ffmpeg")
        .current_dir(dir)
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=s=64x64:r=5",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:sample_rate=44100",
            "-t",
            "12",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-pix_fmt",
            "yuv420p",
            "-g",
            "10",
            "-sc_threshold",
            "0",
            "-c:a",
            "aac",
            "-b:a",
            "64k",
            "-f",
            "hls",
            "-hls_time",
            "2",
            "-hls_list_size",
            "0",
            "-hls_segment_type",
            "fmp4",
            "-master_pl_name",
            "master.m3u8",
            "-var_stream_map",
            "v:0,agroup:aud a:0,agroup:aud",
            "-hls_segment_filename",
            "vs%v/seg%03d.m4s",
            "vs%v/stream.m3u8",
        ])
        .status()
        .expect("ffmpeg should start");
    assert!(
        status.success(),
        "ffmpeg failed to generate fMP4 separate-audio HLS fixture"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn s7_real_fmp4_separate_audio_discontinuity_export() {
    let dir = temp_dir("s7-export");
    generate_fmp4_separate_audio(&dir);

    // Insert a discontinuity before the third video segment.
    let video_playlist = dir.join("vs0").join("stream.m3u8");
    let original = std::fs::read_to_string(&video_playlist).unwrap();
    let modified = original.replace(
        "#EXTINF:2.000000,\nseg002.m4s",
        "#EXT-X-DISCONTINUITY\n#EXTINF:2.000000,\nseg002.m4s",
    );
    assert_ne!(original, modified, "video playlist format changed");
    std::fs::write(&video_playlist, modified).unwrap();

    let master_url = file_url(&dir.join("master.m3u8"));
    let master_bytes = std::fs::read(dir.join("master.m3u8")).unwrap();
    let master = parse_master_playlist(&master_bytes, &master_url).unwrap();
    let selected = select_variant(&master, "64p").unwrap();
    let video_url = selected.variant.uri.clone();
    let audio_url = selected.audio.as_ref().unwrap().uri.clone().unwrap();
    let video_bytes = std::fs::read(url_to_path(&video_url)).unwrap();
    let audio_bytes = std::fs::read(url_to_path(&audio_url)).unwrap();
    let video_playlist = parse_media_playlist(&video_bytes, &video_url).unwrap();
    let audio_playlist = parse_media_playlist(&audio_bytes, &audio_url).unwrap();
    let video_track = kickdl_hls::build_track(&video_playlist, TrackKind::Video).unwrap();
    let audio_track = kickdl_hls::build_track(&audio_playlist, TrackKind::Audio).unwrap();
    assert_eq!(video_track.segments.len(), 6);
    assert!(video_track.segments[0].init.is_some());
    assert_eq!(video_track.segments[2].epoch, 1);
    assert_eq!(video_track.segments[1].epoch, 0);
    // Audio durations are variable, not paired by ordinal with video.
    assert_ne!(
        audio_track.segments[0].duration_us,
        video_track.segments[0].duration_us
    );

    let ranges = vec![
        TimeRange::new("A", 0, 6_000_000),
        TimeRange::new("B", 6_000_000, 12_000_000),
    ];
    let plan = build_plan(PlanInputs {
        source_identity: master_url,
        quality: "64p".to_string(),
        rendition: "fMP4 64x64".to_string(),
        audio_rendition: Some("audio_1".to_string()),
        video: &video_track,
        audio: Some(&audio_track),
        full: false,
        ranges: &ranges,
        allow_predecessors: true,
        max_predecessors: 3,
    })
    .unwrap();
    assert_eq!(plan.tracks.len(), 2);
    assert!(plan.resources.iter().any(|r| r.init));
    let init_count = plan.resources.iter().filter(|r| r.init).count();
    assert_eq!(init_count, 2, "separate video and audio init sections");

    // Materialize planned resources as owned local files.
    let job = dir.join("job");
    let resources_dir = job.join("resources");
    std::fs::create_dir_all(&resources_dir).unwrap();
    let mut resource_map = HashMap::new();
    for resource in &plan.resources {
        let source = url_to_path(&resource.uri);
        let ext = source.extension().and_then(|e| e.to_str()).unwrap_or("bin");
        let cache_key = resource.key.cache_key();
        let rel = format!("resources/{cache_key}.{ext}");
        std::fs::copy(&source, job.join(&rel)).unwrap();
        resource_map.insert(cache_key, rel);
    }
    let manifests = write_local_manifests(&plan, &job.join("manifests"), &resource_map).unwrap();
    let manifests_text = std::fs::read_to_string(
        manifests
            .iter()
            .find(|m| m.range_id == "A" && m.track == TrackKind::Video)
            .unwrap()
            .path
            .clone(),
    )
    .unwrap();
    assert!(manifests_text.contains("#EXT-X-MAP:URI=\"../resources/"));
    assert!(manifests_text.contains("#EXT-X-DISCONTINUITY"));
    assert!(!manifests_text.contains("BYTERANGE"));

    let tools = FfmpegTools::discover();
    tools.check().await.unwrap();
    let destination = dir.join("exports");
    let report = export_plan(ExportRequest {
        plan: &plan,
        manifests: &manifests,
        destination: &destination,
        temp_dir: &job.join("tmp"),
        output: OutputMode::Merged,
        mode: TrimMode::Accurate,
        base_name: Some("fmp4-merged"),
        tools: &tools,
        encoder: VideoEncoder::Cpu,
        cancel: CancellationToken::new(),
    })
    .await
    .unwrap();
    assert_eq!(report.files.len(), 1);
    let file = &report.files[0];
    assert!(
        file.duration_us.abs_diff(12_000_000) <= 500_000,
        "duration {}",
        file.duration_us
    );
    let info = probe_media(&tools.ffprobe, Path::new(&file.path))
        .await
        .unwrap();
    assert!(info.has_video);
    assert!(info.has_audio);
    assert_eq!(info.video_codec.as_deref(), Some("h264"));
    assert_eq!(info.audio_codec.as_deref(), Some("aac"));
    let _ = std::fs::remove_dir_all(&dir);
}
