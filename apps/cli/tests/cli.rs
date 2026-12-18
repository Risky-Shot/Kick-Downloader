//! End-to-end CLI integration tests against the loopback fixture server.

use std::collections::BTreeSet;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

use kickdl_fixture::{
    generate_cyclic_segments, generate_test_clip, ByteRangeMedia, ByteRangeSegment, FixtureConfig,
    FixtureServer, MediaSource,
};
use serde_json::Value;

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_kickdl")
}

fn temp_dir(name: &str) -> PathBuf {
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let id = COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("kickdl-cli-{name}-{}-{id}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn run_cli(args: &[String]) -> Output {
    Command::new(bin())
        .args(args)
        .env_remove("KICK_ACCESS_TOKEN")
        .env_remove("KICK_CREDENTIAL_BROKER")
        .stdin(Stdio::null())
        .output()
        .expect("kickdl binary should start")
}

fn parse_json(output: &Output) -> Value {
    serde_json::from_slice(&output.stdout).unwrap_or_else(|e| {
        panic!(
            "invalid JSON stdout: {e}\nstdout={}\nstderr={}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    })
}

fn s(v: &str) -> String {
    v.to_string()
}

async fn real_fixture(allowed: Option<Vec<(u64, u64)>>) -> (FixtureServer, PathBuf) {
    let dir = temp_dir("segments");
    generate_cyclic_segments(&dir, 48.0, 5).unwrap();
    let media = MediaSource::from_directory(&dir, &["ts"]).unwrap();
    let server = FixtureServer::start(FixtureConfig {
        allowed_segments: allowed,
        media,
        ..Default::default()
    })
    .await
    .unwrap();
    (server, dir)
}

async fn real_byte_range_fixture() -> (FixtureServer, PathBuf, Vec<usize>) {
    let dir = temp_dir("byterange-media");
    let files = generate_cyclic_segments(&dir, 48.0, 5).unwrap();
    let mut bytes = Vec::new();
    let mut segments = Vec::new();
    let mut lengths = Vec::new();
    for path in files {
        let data = std::fs::read(path).unwrap();
        lengths.push(data.len());
        segments.push(ByteRangeSegment {
            offset: bytes.len() as u64,
            length: data.len() as u64,
            duration_us: 6_000_000,
        });
        bytes.extend_from_slice(&data);
    }
    let server = FixtureServer::start(FixtureConfig {
        byte_range_media: Some(ByteRangeMedia { bytes, segments }),
        ..Default::default()
    })
    .await
    .unwrap();
    (server, dir, lengths)
}

fn frame_rgb(path: &Path, t: f64) -> (u8, u8, u8) {
    let output = Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-ss",
            &format!("{t:.3}"),
            "-i",
            &path.to_string_lossy(),
            "-frames:v",
            "1",
            "-vf",
            "scale=1:1",
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgb24",
            "-",
        ])
        .output()
        .expect("ffmpeg frame extraction should run");
    assert!(
        output.status.success(),
        "ffmpeg frame failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stdout.len() >= 3, "no frame data at t={t}");
    (output.stdout[0], output.stdout[1], output.stdout[2])
}

fn assert_red(rgb: (u8, u8, u8), context: &str) {
    assert!(
        rgb.0 > 150 && rgb.1 < 110 && rgb.2 < 110,
        "{context}: expected red, got {rgb:?}"
    );
}

fn assert_orange(rgb: (u8, u8, u8), context: &str) {
    assert!(
        rgb.0 > 170 && (110..225).contains(&rgb.1) && rgb.2 < 110,
        "{context}: expected orange, got {rgb:?}"
    );
}

fn assert_yellow(rgb: (u8, u8, u8), context: &str) {
    assert!(
        rgb.0 > 170 && rgb.1 > 215 && rgb.2 < 120,
        "{context}: expected yellow, got {rgb:?}"
    );
}

fn assert_white(rgb: (u8, u8, u8), context: &str) {
    assert!(
        rgb.0 > 190 && rgb.1 > 190 && rgb.2 > 190,
        "{context}: expected white, got {rgb:?}"
    );
}

fn assert_cyan(rgb: (u8, u8, u8), context: &str) {
    assert!(
        rgb.0 < 130 && rgb.1 > 170 && rgb.2 > 170,
        "{context}: expected cyan, got {rgb:?}"
    );
}

fn count_verified_files(dest: &Path) -> usize {
    let jobs = dest.join(".kickdl").join("jobs");
    let mut count = 0;
    if let Ok(entries) = std::fs::read_dir(&jobs) {
        for job in entries.flatten() {
            let resources = job.path().join("resources");
            if let Ok(files) = std::fs::read_dir(resources) {
                for file in files.flatten() {
                    let name = file.file_name().to_string_lossy().to_string();
                    if !name.starts_with('.') && !name.ends_with(".part") {
                        count += 1;
                    }
                }
            }
        }
    }
    count
}

fn find_job_id(dest: &Path) -> Option<String> {
    let jobs = dest.join(".kickdl").join("jobs");
    let entry = std::fs::read_dir(jobs).ok()?.flatten().next()?;
    Some(entry.file_name().to_string_lossy().to_string())
}

fn wait_child(mut child: Child, timeout: Duration) -> Output {
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            let mut stdout = Vec::new();
            let mut stderr = Vec::new();
            if let Some(mut out) = child.stdout.take() {
                let _ = out.read_to_end(&mut stdout);
            }
            if let Some(mut err) = child.stderr.take() {
                let _ = err.read_to_end(&mut stderr);
            }
            return Output {
                status,
                stdout,
                stderr,
            };
        }
        if start.elapsed() > timeout {
            let _ = child.kill();
            let _ = child.wait();
            let mut stdout = Vec::new();
            let mut stderr = Vec::new();
            if let Some(mut out) = child.stdout.take() {
                let _ = out.read_to_end(&mut stdout);
            }
            if let Some(mut err) = child.stderr.take() {
                let _ = err.read_to_end(&mut stderr);
            }
            panic!(
                "child CLI process did not exit within {timeout:?}\nstdout: {}\nstderr: {}",
                String::from_utf8_lossy(&stdout),
                String::from_utf8_lossy(&stderr)
            );
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s3_accurate_trim_fetches_only_three_segments_and_matches_markers() {
    let (server, seg_dir) = real_fixture(None).await;
    let dest = temp_dir("s3");
    let plan_args = vec![
        s("--fixture"),
        s("--fixture-base"),
        server.base_url(),
        s("plan"),
        s("--source"),
        s("fixture-vod-4h"),
        s("--range"),
        s("01:00:04-01:00:16"),
        s("--dest"),
        dest.display().to_string(),
    ];
    let plan_out = run_cli(&plan_args);
    assert!(
        plan_out.status.success(),
        "plan failed: {}",
        String::from_utf8_lossy(&plan_out.stdout)
    );
    let plan = parse_json(&plan_out);
    assert_eq!(plan["ok"], true);
    assert_eq!(plan["resource_count"], 3);
    assert_eq!(plan["ranges"][0]["tracks"][0]["first_sequence"], 601);
    assert_eq!(plan["ranges"][0]["tracks"][0]["last_sequence"], 603);
    assert_eq!(plan["ranges"][0]["tracks"][0]["front_trim_us"], 4_000_000);
    assert_eq!(plan["ranges"][0]["tracks"][0]["tail_trim_us"], 2_000_000);
    assert!(
        server.media_requests().is_empty(),
        "plan must not fetch media"
    );
    assert_eq!(server.playlist_requests().len(), 2);

    server.reset_logs();
    let download_args = vec![
        s("--fixture"),
        s("--fixture-base"),
        server.base_url(),
        s("download"),
        s("--source"),
        s("fixture-vod-4h"),
        s("--range"),
        s("01:00:04-01:00:16"),
        s("--dest"),
        dest.display().to_string(),
        s("--encoder"),
        s("cpu"),
    ];
    let out = run_cli(&download_args);
    assert!(
        out.status.success(),
        "download failed: {}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let report = parse_json(&out);
    assert_eq!(report["ok"], true);
    assert_eq!(report["download"]["downloaded_count"], 3);
    let files = report["export"]["files"].as_array().unwrap();
    assert_eq!(files.len(), 1);
    let duration = files[0]["duration_us"].as_u64().unwrap();
    assert!(
        duration.abs_diff(12_000_000) <= 500_000,
        "expected 12 s, got {duration} us"
    );
    let media = server.media_requests();
    assert_eq!(media.len(), 3);
    let paths: BTreeSet<String> = media.iter().map(|r| r.path.clone()).collect();
    assert_eq!(
        paths,
        BTreeSet::from([
            "/vod/media/seg-0601.ts".to_string(),
            "/vod/media/seg-0602.ts".to_string(),
            "/vod/media/seg-0603.ts".to_string(),
        ])
    );
    assert!(media.iter().all(|r| r.method == "GET" && r.status == 200));
    let file_path = PathBuf::from(files[0]["path"].as_str().unwrap());
    assert_red(frame_rgb(&file_path, 1.0), "t=1.0 (segment 601)");
    assert_orange(frame_rgb(&file_path, 4.0), "t=4.0 (segment 602)");
    assert_yellow(frame_rgb(&file_path, 10.0), "t=10.0 (segment 603)");

    let _ = std::fs::remove_dir_all(&dest);
    let _ = std::fs::remove_dir_all(&seg_dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s6_accurate_merged_export_5400s_and_join_marker() {
    let (server, seg_dir) = real_fixture(Some(vec![(601, 1200), (1501, 1800)])).await;
    let dest = temp_dir("s6-merged");
    let args = vec![
        s("--fixture"),
        s("--fixture-base"),
        server.base_url(),
        s("download"),
        s("--source"),
        s("fixture-vod-4h"),
        s("--range"),
        s("01:00:00-02:00:00"),
        s("--range"),
        s("02:30:00-03:00:00"),
        s("--output"),
        s("merged"),
        s("--mode"),
        s("accurate"),
        s("--dest"),
        dest.display().to_string(),
        s("--encoder"),
        s("cpu"),
    ];
    let out = run_cli(&args);
    assert!(
        out.status.success(),
        "merged download failed: {}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let report = parse_json(&out);
    assert_eq!(report["download"]["downloaded_count"], 900);
    let media = server.media_requests();
    assert_eq!(media.len(), 900);
    let sequences: BTreeSet<u64> = media.iter().filter_map(|r| r.segment).collect();
    let expected: BTreeSet<u64> = (601..=1200).chain(1501..=1800).collect();
    assert_eq!(sequences, expected);
    assert!(server.denied_media_count() == 0);
    let files = report["export"]["files"].as_array().unwrap();
    assert_eq!(files.len(), 1);
    let duration = files[0]["duration_us"].as_u64().unwrap();
    assert!(
        duration.abs_diff(5_400_000_000) <= 1_000_000,
        "expected 5400 s, got {duration} us"
    );
    let path = PathBuf::from(files[0]["path"].as_str().unwrap());
    assert_white(frame_rgb(&path, 3599.0), "just before merged join");
    assert_cyan(frame_rgb(&path, 3600.5), "just after merged join");
    let _ = std::fs::remove_dir_all(&dest);
    let _ = std::fs::remove_dir_all(&seg_dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s6_accurate_separate_exports_3600_and_1800s() {
    let (server, seg_dir) = real_fixture(Some(vec![(601, 1200), (1501, 1800)])).await;
    let dest = temp_dir("s6-separate");
    let args = vec![
        s("--fixture"),
        s("--fixture-base"),
        server.base_url(),
        s("download"),
        s("--source"),
        s("fixture-vod-4h"),
        s("--range"),
        s("01:00:00-02:00:00"),
        s("--range"),
        s("02:30:00-03:00:00"),
        s("--output"),
        s("separate"),
        s("--mode"),
        s("accurate"),
        s("--dest"),
        dest.display().to_string(),
        s("--encoder"),
        s("cpu"),
    ];
    let out = run_cli(&args);
    assert!(
        out.status.success(),
        "separate download failed: {}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let report = parse_json(&out);
    assert_eq!(report["download"]["downloaded_count"], 900);
    let files = report["export"]["files"].as_array().unwrap();
    assert_eq!(files.len(), 2);
    let d0 = files[0]["duration_us"].as_u64().unwrap();
    let d1 = files[1]["duration_us"].as_u64().unwrap();
    assert!(d0.abs_diff(3_600_000_000) <= 1_000_000, "A duration {d0}");
    assert!(d1.abs_diff(1_800_000_000) <= 1_000_000, "B duration {d1}");
    let path_a = PathBuf::from(files[0]["path"].as_str().unwrap());
    let path_b = PathBuf::from(files[1]["path"].as_str().unwrap());
    assert!(path_a.ends_with("export-A.mp4"));
    assert!(path_b.ends_with("export-B.mp4"));
    assert_red(frame_rgb(&path_a, 1.0), "A starts at segment 601 (red)");
    assert_cyan(frame_rgb(&path_b, 1.0), "B starts at segment 1501 (cyan)");
    let _ = std::fs::remove_dir_all(&dest);
    let _ = std::fs::remove_dir_all(&seg_dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn s8_local_import_trim_merge_and_safe_names() {
    let dir = temp_dir("s8-local");
    let input = dir.join("input.ts");
    generate_test_clip(&input, 20.0, "64x64", 5, "red", 440).unwrap();
    let dest = dir.join("exports");
    let inspect_args = vec![s("inspect"), s("--source"), input.display().to_string()];
    let out = run_cli(&inspect_args);
    assert!(out.status.success());
    let inspect = parse_json(&out);
    assert_eq!(inspect["source_type"], "local_file");
    let dur = inspect["duration_us"].as_u64().unwrap();
    assert!((19_000_000..=21_000_000).contains(&dur), "duration {dur}");

    let plan_args = vec![
        s("plan"),
        s("--source"),
        input.display().to_string(),
        s("--range"),
        s("00:00:05-00:00:15"),
    ];
    let out = run_cli(&plan_args);
    assert!(out.status.success());
    let plan = parse_json(&out);
    assert_eq!(plan["nominal_duration_us"], 10_000_000);
    assert_eq!(plan["media_requests"], 0);

    let dl_args = vec![
        s("download"),
        s("--source"),
        input.display().to_string(),
        s("--range"),
        s("00:00:05-00:00:15"),
        s("--name"),
        s("../evil"),
        s("--dest"),
        dest.display().to_string(),
    ];
    let out = run_cli(&dl_args);
    assert!(
        out.status.success(),
        "local download failed: {}",
        String::from_utf8_lossy(&out.stdout)
    );
    let report = parse_json(&out);
    let files = report["export"]["files"].as_array().unwrap();
    assert_eq!(files.len(), 1);
    let first_path = PathBuf::from(files[0]["path"].as_str().unwrap());
    assert_eq!(first_path.parent().unwrap(), dest.as_path());
    let file_name = first_path
        .file_name()
        .unwrap()
        .to_string_lossy()
        .to_string();
    assert!(!file_name.contains(".."), "unsafe name {file_name}");
    assert!(!file_name.contains('/') && !file_name.contains('\\'));
    let first_duration = files[0]["duration_us"].as_u64().unwrap();
    assert!(
        first_duration.abs_diff(10_000_000) <= 500_000,
        "local range duration {first_duration}"
    );
    let first_sha = files[0]["sha256"].as_str().unwrap().to_string();

    // Running the same command again must not overwrite the existing file.
    let out2 = run_cli(&dl_args);
    assert!(out2.status.success());
    let report2 = parse_json(&out2);
    let second_path = PathBuf::from(report2["export"]["files"][0]["path"].as_str().unwrap());
    assert_ne!(first_path, second_path);
    assert!(first_path.exists());
    assert!(second_path.exists());

    let full_args = vec![
        s("download"),
        s("--source"),
        input.display().to_string(),
        s("--full"),
        s("--dest"),
        dest.display().to_string(),
    ];
    let out_full = run_cli(&full_args);
    assert!(out_full.status.success());
    let full_report = parse_json(&out_full);
    let full_duration = full_report["export"]["files"][0]["duration_us"]
        .as_u64()
        .unwrap();
    assert!(
        full_duration.abs_diff(20_000_000) <= 500_000,
        "full local duration {full_duration}"
    );
    let _ = first_sha;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn s7_real_media_byte_range_hls_export_with_markers() {
    let (server, seg_dir, lengths) = real_byte_range_fixture().await;
    let dest = temp_dir("byterange-export");
    let url = format!("{}/byterange/playlist.m3u8", server.base_url());

    // Plan only: 3 selected byte-range segments, zero media requests.
    let plan_out = run_cli(&[
        s("--fixture"),
        s("--fixture-base"),
        server.base_url(),
        s("plan"),
        s("--source"),
        url.clone(),
        s("--range"),
        s("00:00:04-00:00:16"),
    ]);
    assert!(
        plan_out.status.success(),
        "byte-range plan failed: {}",
        String::from_utf8_lossy(&plan_out.stdout)
    );
    let plan = parse_json(&plan_out);
    assert_eq!(plan["ok"], true);
    assert_eq!(plan["resource_count"], 3);
    assert_eq!(plan["ranges"][0]["tracks"][0]["first_sequence"], 1);
    assert_eq!(plan["ranges"][0]["tracks"][0]["last_sequence"], 3);
    assert_eq!(plan["ranges"][0]["tracks"][0]["front_trim_us"], 4_000_000);
    assert_eq!(plan["ranges"][0]["tracks"][0]["tail_trim_us"], 2_000_000);
    assert!(
        server.media_requests().is_empty(),
        "plan must not fetch byte-range media"
    );
    assert_eq!(server.playlist_requests().len(), 1);
    server.reset_logs();

    let out = run_cli(&[
        s("--fixture"),
        s("--fixture-base"),
        server.base_url(),
        s("download"),
        s("--source"),
        url.clone(),
        s("--range"),
        s("00:00:04-00:00:16"),
        s("--mode"),
        s("accurate"),
        s("--encoder"),
        s("cpu"),
        s("--dest"),
        dest.display().to_string(),
    ]);
    assert!(
        out.status.success(),
        "byte-range download failed: {}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let report = parse_json(&out);
    assert_eq!(report["download"]["downloaded_count"], 3);
    let files = report["export"]["files"].as_array().unwrap();
    assert_eq!(files.len(), 1);
    let duration = files[0]["duration_us"].as_u64().unwrap();
    assert!(
        duration.abs_diff(12_000_000) <= 500_000,
        "expected 12 s byte-range export, got {duration} us"
    );

    let media = server.media_requests();
    assert_eq!(media.len(), 3);
    assert!(
        media
            .iter()
            .all(|r| r.method == "GET" && r.path == "/byterange/all.ts" && r.status == 206),
        "every byte-range GET must return 206 from /byterange/all.ts"
    );
    let ranges: BTreeSet<String> = media.iter().filter_map(|r| r.range.clone()).collect();
    let expected_ranges: BTreeSet<String> = (0..3)
        .map(|i| {
            let offset: usize = lengths[..i].iter().sum();
            let end = offset + lengths[i] - 1;
            format!("bytes={offset}-{end}")
        })
        .collect();
    assert_eq!(ranges, expected_ranges);
    let bytes_sent: u64 = media.iter().map(|r| r.bytes_sent).sum();
    assert_eq!(bytes_sent, lengths[..3].iter().sum::<usize>() as u64);

    // Each saved range is its own local file, so the local manifest has no
    // remote byte offsets.
    let job_id = find_job_id(&dest).unwrap();
    let manifest = dest
        .join(".kickdl")
        .join("jobs")
        .join(&job_id)
        .join("manifests")
        .join("range-A-video.m3u8");
    let manifest_text = std::fs::read_to_string(&manifest).unwrap();
    assert!(
        !manifest_text.contains("BYTERANGE"),
        "local manifest must remove byte-range tags"
    );
    assert_eq!(count_verified_files(&dest), 3);

    let output = PathBuf::from(files[0]["path"].as_str().unwrap());
    assert_red(frame_rgb(&output, 1.0), "byte-range t=1.0 (segment 1)");
    assert_orange(frame_rgb(&output, 4.0), "byte-range t=4.0 (segment 2)");
    assert_yellow(frame_rgb(&output, 11.0), "byte-range t=11.0 (segment 3)");

    let _ = std::fs::remove_dir_all(&dest);
    let _ = std::fs::remove_dir_all(&seg_dir);
}

fn generate_mp4_clip(path: &Path, seconds: f64) {
    let status = Command::new("ffmpeg")
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            &format!("color=c=blue:s=64x64:r=5:d={seconds}"),
            "-f",
            "lavfi",
            "-i",
            &format!("sine=frequency=330:sample_rate=44100:duration={seconds}"),
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "aac",
            "-b:a",
            "64k",
            "-shortest",
            "-movflags",
            "+faststart",
            "-f",
            "mp4",
            path.to_string_lossy().as_ref(),
        ])
        .status()
        .unwrap();
    assert!(status.success(), "ffmpeg mp4 clip generation failed");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn s8_direct_mp4_full_download_only_and_capability_pages() {
    let dir = temp_dir("s8-mp4");
    let clip = dir.join("clip.mp4");
    generate_mp4_clip(&clip, 8.0);
    let bytes = std::fs::read(&clip).unwrap();
    let server = FixtureServer::start(FixtureConfig {
        extra_files: vec![("clip.mp4".to_string(), bytes)],
        ..Default::default()
    })
    .await
    .unwrap();
    let url = format!("{}/files/clip.mp4", server.base_url());
    let dest = dir.join("exports");

    // Inspect does not fetch media.
    let inspect = run_cli(&[
        s("--fixture"),
        s("--fixture-base"),
        server.base_url(),
        s("inspect"),
        s("--source"),
        url.clone(),
    ]);
    assert!(inspect.status.success());
    let inspect_json = parse_json(&inspect);
    assert_eq!(inspect_json["source_type"], "direct_mp4");
    assert_eq!(inspect_json["partial_download_supported"], false);
    assert!(server.media_requests().is_empty());

    // Remote MP4 partial job is rejected without a transfer.
    let plan = run_cli(&[
        s("--fixture"),
        s("--fixture-base"),
        server.base_url(),
        s("plan"),
        s("--source"),
        url.clone(),
        s("--range"),
        s("00:00:01-00:00:03"),
    ]);
    assert!(!plan.status.success());
    let plan_json = parse_json(&plan);
    assert_eq!(plan_json["error"]["code"], "remote_mp4_partial_unsupported");
    assert!(server.media_requests().is_empty());

    // Explicit full download streams once and publishes safely.
    let dl = run_cli(&[
        s("--fixture"),
        s("--fixture-base"),
        server.base_url(),
        s("download"),
        s("--source"),
        url.clone(),
        s("--full"),
        s("--dest"),
        dest.display().to_string(),
    ]);
    assert!(
        dl.status.success(),
        "direct mp4 failed: {}",
        String::from_utf8_lossy(&dl.stdout)
    );
    let dl_json = parse_json(&dl);
    let files = dl_json["export"]["files"].as_array().unwrap();
    assert_eq!(files.len(), 1);
    let first_path = PathBuf::from(files[0]["path"].as_str().unwrap());
    assert!(first_path.ends_with("clip.mp4"));
    let dur = files[0]["duration_us"].as_u64().unwrap();
    assert!(dur.abs_diff(8_000_000) <= 500_000, "mp4 duration {dur}");
    let media = server.media_requests();
    assert_eq!(media.len(), 1);
    assert_eq!(media[0].method, "GET");
    assert_eq!(media[0].path, "/files/clip.mp4");

    let dl2 = run_cli(&[
        s("--fixture"),
        s("--fixture-base"),
        server.base_url(),
        s("download"),
        s("--source"),
        url.clone(),
        s("--full"),
        s("--dest"),
        dest.display().to_string(),
    ]);
    assert!(dl2.status.success());
    let dl2_json = parse_json(&dl2);
    let second_path = PathBuf::from(dl2_json["export"]["files"][0]["path"].as_str().unwrap());
    assert_ne!(first_path, second_path);
    assert!(first_path.exists() && second_path.exists());
    assert_eq!(
        second_path.file_name().unwrap().to_string_lossy(),
        "clip (1).mp4"
    );

    // Unsupported Kick clip pages: clear capability messaging and no transfers.
    let clip_page = run_cli(&[
        s("inspect"),
        s("--source"),
        s("https://kick.com/example/clips/clip_01abc"),
    ]);
    assert!(clip_page.status.success());
    let clip_json = parse_json(&clip_page);
    assert_eq!(clip_json["source_type"], "unsupported_page");
    assert_eq!(clip_json["media_type"], "clip");
    assert!(clip_json["recovery"]
        .as_str()
        .unwrap()
        .contains("native clip download action"));
    assert_eq!(clip_json["capabilities"]["vod_listing"]["supported"], false);
    assert_eq!(
        clip_json["capabilities"]["clip_listing"]["supported"],
        false
    );
    assert_eq!(
        clip_json["capabilities"]["media_resolution"]["supported"],
        true
    );

    let plan_page = run_cli(&[
        s("plan"),
        s("--source"),
        s("https://kick.com/example/clips/clip_01abc"),
    ]);
    assert!(!plan_page.status.success());
    let plan_json = parse_json(&plan_page);
    assert_eq!(plan_json["error"]["code"], "capability_unsupported");

    let channel = run_cli(&[s("inspect"), s("--source"), s("https://kick.com/example")]);
    assert!(channel.status.success());
    let channel_json = parse_json(&channel);
    assert_eq!(channel_json["source_type"], "channel");
    if channel_json.get("lookup_error").is_some() {
        let code = channel_json["lookup_error"]["code"].as_str().unwrap_or("");
        assert!(
            code == "needs_input" || code == "capability_unsupported",
            "unexpected lookup error code {code}"
        );
    }
    assert_eq!(
        channel_json["capabilities"]["vod_listing"]["supported"],
        false
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s5_cli_kill_after_650_and_resume_fetches_250() {
    let server = FixtureServer::start(FixtureConfig {
        allowed_segments: Some(vec![(601, 1200), (1501, 1800)]),
        ..Default::default()
    })
    .await
    .unwrap();
    let dest = temp_dir("s5-cli");
    let args = vec![
        s("--fixture"),
        s("--fixture-base"),
        server.base_url(),
        s("download"),
        s("--source"),
        s("fixture-vod-4h"),
        s("--range"),
        s("01:00:00-02:00:00"),
        s("--range"),
        s("02:30:00-03:00:00"),
        s("--dest"),
        dest.display().to_string(),
    ];
    server.stall_after_completed(Some(650));
    server.reset_logs();
    let mut child = Command::new(bin())
        .args(&args)
        .env_remove("KICK_ACCESS_TOKEN")
        .env_remove("KICK_CREDENTIAL_BROKER")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let start = Instant::now();
    loop {
        if server.completed_media_count() >= 650 && count_verified_files(&dest) >= 650 {
            break;
        }
        if start.elapsed() > Duration::from_secs(20) {
            let _ = child.kill();
            panic!("did not reach 650 verified resources");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    // Give workers a moment to finish writing the last verified files.
    std::thread::sleep(Duration::from_millis(300));
    child.kill().unwrap();
    let _ = child.wait();
    assert_eq!(count_verified_files(&dest), 650);
    server.release_stalled();
    tokio::time::sleep(Duration::from_millis(250)).await;
    server.reset_logs();

    // Resume reuses 650 verified resources and fetches only the remaining 250.
    let resume = run_cli(&args);
    // Synthetic fixture bytes are not decodable media, so export fails after
    // all transports complete. The transport counts are the evidence here.
    assert!(!resume.status.success());
    assert_eq!(server.media_requests().len(), 250);
    let sequences: BTreeSet<u64> = server
        .media_requests()
        .iter()
        .filter_map(|r| r.segment)
        .collect();
    assert_eq!(sequences.len(), 250);
    assert_eq!(count_verified_files(&dest), 900);
    let _ = std::fs::remove_dir_all(&dest);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s9_cli_cancel_marker_cancels_running_job() {
    let server = FixtureServer::start(FixtureConfig::default())
        .await
        .unwrap();
    let dest = temp_dir("cancel");
    server.stall_after_completed(Some(0));
    let args = vec![
        s("--fixture"),
        s("--fixture-base"),
        server.base_url(),
        s("download"),
        s("--source"),
        s("fixture-vod-4h"),
        s("--range"),
        s("01:00:04-01:00:16"),
        s("--dest"),
        dest.display().to_string(),
    ];
    let child = Command::new(bin())
        .args(&args)
        .env_remove("KICK_ACCESS_TOKEN")
        .env_remove("KICK_CREDENTIAL_BROKER")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let start = Instant::now();
    let job_id = loop {
        if let Some(id) = find_job_id(&dest) {
            break id;
        }
        if start.elapsed() > Duration::from_secs(10) {
            panic!("job folder did not appear");
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    tokio::time::sleep(Duration::from_millis(300)).await;
    let cancel = run_cli(&[
        s("cancel"),
        s("--dest"),
        dest.display().to_string(),
        s("--job-id"),
        job_id.clone(),
    ]);
    assert!(
        cancel.status.success(),
        "cancel failed: {}",
        String::from_utf8_lossy(&cancel.stdout)
    );
    let out = wait_child(child, Duration::from_secs(10));
    assert!(!out.status.success());
    let json = parse_json(&out);
    assert_eq!(json["error"]["code"], "cancelled");
    server.release_stalled();
    let _ = std::fs::remove_dir_all(&dest);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s8_full_vod_real_media_export_with_markers() {
    let seg_dir = temp_dir("full-segments");
    generate_cyclic_segments(&seg_dir, 48.0, 5).unwrap();
    let media = MediaSource::from_directory(&seg_dir, &["ts"]).unwrap();
    let server = FixtureServer::start(FixtureConfig {
        durations_us: vec![6_000_000; 8],
        media,
        ..Default::default()
    })
    .await
    .unwrap();
    let dest = temp_dir("full-vod");
    let out = run_cli(&[
        s("--fixture"),
        s("--fixture-base"),
        server.base_url(),
        s("download"),
        s("--source"),
        s("fixture-vod-4h"),
        s("--full"),
        s("--dest"),
        dest.display().to_string(),
        s("--encoder"),
        s("cpu"),
    ]);
    assert!(
        out.status.success(),
        "full VOD download failed: {}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let report = parse_json(&out);
    assert_eq!(report["download"]["downloaded_count"], 8);
    let media_requests = server.media_requests();
    assert_eq!(media_requests.len(), 8);
    let sequences: BTreeSet<u64> = media_requests.iter().filter_map(|r| r.segment).collect();
    assert_eq!(sequences, (1..=8).collect());
    let files = report["export"]["files"].as_array().unwrap();
    assert_eq!(files.len(), 1);
    let duration = files[0]["duration_us"].as_u64().unwrap();
    assert!(
        duration.abs_diff(48_000_000) <= 1_000_000,
        "expected 48 s full VOD, got {duration} us"
    );
    let output = PathBuf::from(files[0]["path"].as_str().unwrap());
    assert_red(frame_rgb(&output, 1.0), "full VOD t=1.0 (segment 1)");
    assert_orange(frame_rgb(&output, 7.0), "full VOD t=7.0 (segment 2)");
    assert_yellow(frame_rgb(&output, 13.0), "full VOD t=13.0 (segment 3)");
    assert_white(frame_rgb(&output, 43.0), "full VOD t=43.0 (segment 8)");
    let _ = std::fs::remove_dir_all(&dest);
    let _ = std::fs::remove_dir_all(&seg_dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s9_cancel_marker_stops_encoding_and_kills_ffmpeg() {
    let (server, seg_dir) = real_fixture(None).await;
    let dest = temp_dir("encode-cancel");
    let args = vec![
        s("--fixture"),
        s("--fixture-base"),
        server.base_url(),
        s("download"),
        s("--source"),
        s("fixture-vod-4h"),
        s("--range"),
        s("01:00:00-03:00:00"),
        s("--mode"),
        s("accurate"),
        s("--encoder"),
        s("cpu"),
        s("--dest"),
        dest.display().to_string(),
    ];
    let mut child = Command::new(bin())
        .args(&args)
        .env_remove("KICK_ACCESS_TOKEN")
        .env_remove("KICK_CREDENTIAL_BROKER")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let start = Instant::now();
    let (job_id, temp_output) = 'wait: loop {
        if let Some(job_id) = find_job_id(&dest) {
            let tmp = dest.join(".kickdl").join("jobs").join(&job_id).join("tmp");
            if let Ok(entries) = std::fs::read_dir(&tmp) {
                for entry in entries.flatten() {
                    let name = entry.file_name().to_string_lossy().to_string();
                    if name.starts_with("out-") && name.ends_with(".mp4") {
                        break 'wait (job_id, entry.path());
                    }
                }
            }
        }
        if let Some(status) = child.try_wait().unwrap() {
            panic!("CLI exited before encoding started: {status}");
        }
        if start.elapsed() > Duration::from_secs(30) {
            let _ = child.kill();
            panic!("encoding did not start within 30 s");
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let marker = dest
        .join(".kickdl")
        .join("jobs")
        .join(&job_id)
        .join(".cancel");
    std::fs::write(&marker, b"cancel").unwrap();
    let out = wait_child(child, Duration::from_secs(10));
    assert!(!out.status.success());
    let json = parse_json(&out);
    assert_eq!(json["error"]["code"], "cancelled");
    // The FFmpeg child must stop and release its temp output. On Windows a
    // still-running child keeps the file locked.
    let mut released = false;
    for _ in 0..30 {
        if std::fs::remove_file(&temp_output).is_ok() || !temp_output.exists() {
            released = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(released, "FFmpeg child still holds the temp output");
    let published: Vec<PathBuf> = std::fs::read_dir(&dest)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("mp4"))
        .collect();
    assert!(published.is_empty(), "cancelled job published output");
    let _ = std::fs::remove_dir_all(&dest);
    let _ = std::fs::remove_dir_all(&seg_dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn s9_failed_encoding_publishes_nothing_and_keeps_cache() {
    let server = FixtureServer::start(FixtureConfig::default())
        .await
        .unwrap();
    let dest = temp_dir("failed-encode");
    let out = run_cli(&[
        s("--fixture"),
        s("--fixture-base"),
        server.base_url(),
        s("download"),
        s("--source"),
        s("fixture-vod-4h"),
        s("--range"),
        s("01:00:04-01:00:16"),
        s("--dest"),
        dest.display().to_string(),
        s("--encoder"),
        s("cpu"),
    ]);
    assert!(!out.status.success());
    let json = parse_json(&out);
    assert_eq!(json["error"]["code"], "media_error");
    let published: Vec<PathBuf> = std::fs::read_dir(&dest)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("mp4"))
        .collect();
    assert!(published.is_empty(), "failed encoding published output");
    assert!(
        count_verified_files(&dest) >= 3,
        "verified cache must survive failed encoding"
    );
    let _ = std::fs::remove_dir_all(&dest);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn query_tokens_are_redacted_in_output_and_database() {
    let server = FixtureServer::start(FixtureConfig::default())
        .await
        .unwrap();
    let dest = temp_dir("redact");
    let secret = "supersecret-token-value";
    let url = format!("{}/vod.m3u8?token={secret}", server.base_url());
    let args = vec![
        s("--fixture"),
        s("--fixture-base"),
        server.base_url(),
        s("download"),
        s("--source"),
        url,
        s("--range"),
        s("01:00:00-01:00:06"),
        s("--dest"),
        dest.display().to_string(),
    ];
    let out = run_cli(&args);
    // Synthetic fixture media cannot be decoded, so export fails after the
    // transfer. Check stdout, stderr and the persisted database for secrets.
    assert!(!out.status.success());
    assert!(!String::from_utf8_lossy(&out.stdout).contains(secret));
    assert!(!String::from_utf8_lossy(&out.stderr).contains(secret));
    let db = dest.join(".kickdl").join("state.sqlite3");
    let db_bytes = std::fs::read(&db).unwrap();
    assert!(!db_bytes
        .windows(secret.len())
        .any(|w| w == secret.as_bytes()));
    let report = parse_json(&out);
    assert_eq!(report["error"]["code"], "media_error");
    let _ = std::fs::remove_dir_all(&dest);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn fast_mode_copies_and_reports_boundary_warning() {
    let (server, seg_dir) = real_fixture(None).await;
    let dest = temp_dir("fast");
    let args = vec![
        s("--fixture"),
        s("--fixture-base"),
        server.base_url(),
        s("download"),
        s("--source"),
        s("fixture-vod-4h"),
        s("--range"),
        s("00:00:05-00:00:17"),
        s("--mode"),
        s("fast"),
        s("--dest"),
        dest.display().to_string(),
        s("--encoder"),
        s("cpu"),
    ];
    let out = run_cli(&args);
    assert!(
        out.status.success(),
        "fast download failed: {}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let report = parse_json(&out);
    let files = report["export"]["files"].as_array().unwrap();
    assert_eq!(files.len(), 1);
    let duration = files[0]["duration_us"].as_u64().unwrap();
    assert!(
        duration.abs_diff(12_000_000) <= 2_000_000,
        "fast duration {duration}"
    );
    let warnings = report["export"]["warnings"].as_array().unwrap();
    assert!(
        warnings
            .iter()
            .any(|w| w.as_str().unwrap_or("").contains("fast mode")),
        "fast mode must show a boundary warning"
    );
    let media = server.media_requests();
    assert_eq!(media.len(), 3);
    let sequences: BTreeSet<u64> = media.iter().filter_map(|r| r.segment).collect();
    assert_eq!(sequences, BTreeSet::from([1, 2, 3]));
    let _ = std::fs::remove_dir_all(&dest);
    let _ = std::fs::remove_dir_all(&seg_dir);
}
