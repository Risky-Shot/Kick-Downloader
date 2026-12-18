//! Transport proof tests against the loopback fixture server.
//! These tests use synthetic responses only for isolated transport checks.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use kickdl_core::{AppError, ErrorKind, Result, TimeRange};
use kickdl_downloader::{download_plan, DownloadConfig, DownloadContext, HttpClient, JobPaths};
use kickdl_fixture::{FixtureConfig, FixtureServer, MediaSource};
use kickdl_hls::{
    build_plan, parse_playlist, select_variant, ParsedPlaylist, Plan, PlanInputs, TrackKind,
};
use kickdl_storage::Storage;

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("kickdl-transport-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn test_config() -> DownloadConfig {
    DownloadConfig {
        allow_loopback_http: true,
        base_backoff_ms: 5,
        max_backoff_ms: 20,
        ..DownloadConfig::default()
    }
}

async fn plan_from_playlist(
    http: &HttpClient,
    url: &str,
    quality: &str,
    full: bool,
    ranges: &[TimeRange],
) -> Result<Plan> {
    let cancel = tokio_util::sync::CancellationToken::new();
    let (bytes, final_url) = http.fetch_playlist(url, &cancel).await?;
    let parsed = parse_playlist(&bytes, &final_url)?;
    let (video_media, audio_media) = match parsed {
        ParsedPlaylist::Media(media) => (media, None),
        ParsedPlaylist::Master(master) => {
            let selected = select_variant(&master, quality)?;
            let (vbytes, vfinal) = http.fetch_playlist(&selected.variant.uri, &cancel).await?;
            let video = match parse_playlist(&vbytes, &vfinal)? {
                ParsedPlaylist::Media(m) => m,
                ParsedPlaylist::Master(_) => panic!("variant is master"),
            };
            let audio = match &selected.audio {
                Some(a) => {
                    let uri = a.uri.as_ref().unwrap();
                    let (abytes, afinal) = http.fetch_playlist(uri, &cancel).await?;
                    make_media(&abytes, &afinal)
                }
                None => None,
            };
            (video, audio)
        }
    };
    let video_track = kickdl_hls::build_track(&video_media, TrackKind::Video)?;
    let audio_track = match &audio_media {
        Some(media) => Some(kickdl_hls::build_track(media, TrackKind::Audio)?),
        None => None,
    };
    build_plan(PlanInputs {
        source_identity: kickdl_core::redact_url(&final_url),
        quality: quality.to_string(),
        rendition: "test".to_string(),
        audio_rendition: None,
        video: &video_track,
        audio: audio_track.as_ref(),
        full,
        ranges,
        allow_predecessors: true,
        max_predecessors: 3,
    })
}

fn make_media(bytes: &[u8], base: &str) -> Option<kickdl_hls::MediaPlaylist> {
    match parse_playlist(bytes, base).unwrap() {
        ParsedPlaylist::Media(m) => Some(m),
        ParsedPlaylist::Master(_) => None,
    }
}

fn media_sequences(requests: &[kickdl_fixture::RequestLog]) -> BTreeSet<u64> {
    requests
        .iter()
        .filter_map(|r| r.segment)
        .collect::<BTreeSet<_>>()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s1_exactly_900_distinct_media_requests() {
    let config = FixtureConfig {
        allowed_segments: Some(vec![(601, 1200), (1501, 1800)]),
        ..Default::default()
    };
    let server = FixtureServer::start(config).await.unwrap();
    let http = HttpClient::new(true).unwrap();
    let ranges = vec![
        TimeRange::new("A", 3_600_000_000, 7_200_000_000),
        TimeRange::new("B", 9_000_000_000, 10_800_000_000),
    ];
    let plan = plan_from_playlist(&http, &server.playlist_url(), "best", false, &ranges)
        .await
        .unwrap();
    assert_eq!(plan.resources.len(), 900);
    // Plan mode fetches playlists only.
    assert!(server.media_requests().is_empty(), "plan fetched media");
    assert_eq!(server.playlist_requests().len(), 2);
    assert_eq!(server.denied_media_count(), 0);

    server.reset_logs();
    let dest = temp_dir("s1");
    let paths = JobPaths::new(&dest, "s1").unwrap();
    let storage = Storage::open(dest.join(".kickdl").join("state.sqlite3")).unwrap();
    let ctx = DownloadContext::new(test_config()).unwrap();
    let report = download_plan(&plan, &paths, "s1", Some(&storage), &ctx, None)
        .await
        .unwrap();
    assert_eq!(report.total_resources, 900);
    assert_eq!(report.downloaded_count, 900);
    assert_eq!(report.reused_count, 0);

    let media = server.media_requests();
    assert_eq!(media.len(), 900, "expected exactly 900 media GETs");
    assert_eq!(server.playlist_requests().len(), 0);
    assert_eq!(server.denied_media_count(), 0);
    assert_eq!(server.completed_media_count(), 900);
    for log in &media {
        assert_eq!(log.method, "GET");
        assert_eq!(log.status, 200);
        assert!(log.range.is_none());
        assert!(log.path.starts_with("/vod/media/seg-"));
        assert!(!log.path.contains(".."));
    }
    let sequences = media_sequences(&media);
    assert_eq!(sequences.len(), 900, "all media requests must be distinct");
    let expected: BTreeSet<u64> = (601..=1200).chain(1501..=1800).collect();
    assert_eq!(sequences, expected);
    let forbidden: Vec<u64> = sequences
        .iter()
        .copied()
        .filter(|s| *s <= 600 || (1201..=1500).contains(s) || *s >= 1801)
        .collect();
    assert!(forbidden.is_empty());

    // Second run reuses verified resources without media requests.
    let ctx2 = DownloadContext::new(test_config()).unwrap();
    let report2 = download_plan(&plan, &paths, "s1", Some(&storage), &ctx2, None)
        .await
        .unwrap();
    assert_eq!(report2.reused_count, 900);
    assert_eq!(report2.downloaded_count, 0);
    assert_eq!(server.media_requests().len(), 900);
    let _ = std::fs::remove_dir_all(&dest);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s2_seven_second_fixture_773_segments() {
    let server = FixtureServer::start(FixtureConfig::seven_second_fixture(MediaSource::Synthetic))
        .await
        .unwrap();
    let http = HttpClient::new(true).unwrap();
    let ranges = vec![
        TimeRange::new("A", 3_600_000_000, 7_200_000_000),
        TimeRange::new("B", 9_000_000_000, 10_800_000_000),
    ];
    let plan = plan_from_playlist(&http, &server.playlist_url(), "best", false, &ranges)
        .await
        .unwrap();
    assert_eq!(plan.resources.len(), 773);
    assert_eq!(plan.ranges[0].tracks[0].segments.len(), 515);
    assert_eq!(plan.ranges[1].tracks[0].segments.len(), 258);
    assert_eq!(plan.ranges[0].tracks[0].first_start_us, 3_598_000_000);
    assert_eq!(plan.ranges[0].tracks[0].front_trim_us, 2_000_000);
    assert_eq!(plan.ranges[1].tracks[0].front_trim_us, 5_000_000);
    server.reset_logs();
    let dest = temp_dir("s2");
    let paths = JobPaths::new(&dest, "s2").unwrap();
    let storage = Storage::open(dest.join(".kickdl").join("state.sqlite3")).unwrap();
    let ctx = DownloadContext::new(test_config()).unwrap();
    let report = download_plan(&plan, &paths, "s2", Some(&storage), &ctx, None)
        .await
        .unwrap();
    assert_eq!(report.downloaded_count, 773);
    let media = server.media_requests();
    assert_eq!(media.len(), 773);
    let sequences = media_sequences(&media);
    assert_eq!(sequences.len(), 773);
    let expected: BTreeSet<u64> = (515..=1029).chain(1286..=1543).collect();
    assert_eq!(sequences, expected);
    let _ = std::fs::remove_dir_all(&dest);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s4_overlap_fetches_900_unique_segments() {
    let server = FixtureServer::start(FixtureConfig::default())
        .await
        .unwrap();
    let http = HttpClient::new(true).unwrap();
    let ranges = vec![
        TimeRange::new("A", 3_600_000_000, 7_200_000_000),
        TimeRange::new("B", 5_400_000_000, 9_000_000_000),
    ];
    let plan = plan_from_playlist(&http, &server.playlist_url(), "best", false, &ranges)
        .await
        .unwrap();
    assert_eq!(plan.resources.len(), 900);
    assert_eq!(plan.nominal_duration_us, 7_200_000_000);
    assert_eq!(plan.unique_transfer_duration_us, 5_400_000_000);
    server.reset_logs();
    let dest = temp_dir("s4");
    let paths = JobPaths::new(&dest, "s4").unwrap();
    let storage = Storage::open(dest.join(".kickdl").join("state.sqlite3")).unwrap();
    let ctx = DownloadContext::new(test_config()).unwrap();
    let report = download_plan(&plan, &paths, "s4", Some(&storage), &ctx, None)
        .await
        .unwrap();
    assert_eq!(report.downloaded_count, 900);
    let media = server.media_requests();
    assert_eq!(media.len(), 900);
    let sequences = media_sequences(&media);
    assert_eq!(sequences.len(), 900);
    let expected: BTreeSet<u64> = (601..=1500).collect();
    assert_eq!(sequences, expected);
    let _ = std::fs::remove_dir_all(&dest);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s7_byte_ranges_require_matching_206_and_content_range() {
    let server = FixtureServer::start(FixtureConfig::default())
        .await
        .unwrap();
    let http = HttpClient::new(true).unwrap();
    let url = format!("{}/bytes/playlist.m3u8", server.base_url());
    let ranges = vec![TimeRange::new("A", 2_000_000, 6_000_000)];
    let plan = plan_from_playlist(&http, &url, "best", false, &ranges)
        .await
        .unwrap();
    assert_eq!(plan.resources.len(), 2);
    assert_eq!(plan.resources[0].byte_range.as_ref().unwrap().offset, 100);
    assert_eq!(plan.resources[1].byte_range.as_ref().unwrap().offset, 200);
    server.reset_logs();
    let dest = temp_dir("s7-range");
    let paths = JobPaths::new(&dest, "s7-range").unwrap();
    let storage = Storage::open(dest.join(".kickdl").join("state.sqlite3")).unwrap();
    let ctx = DownloadContext::new(test_config()).unwrap();
    let report = download_plan(&plan, &paths, "s7-range", Some(&storage), &ctx, None)
        .await
        .unwrap();
    assert_eq!(report.downloaded_count, 2);
    let media = server.media_requests();
    assert_eq!(media.len(), 2);
    let ranges_requested: BTreeSet<String> = media.iter().filter_map(|r| r.range.clone()).collect();
    assert_eq!(
        ranges_requested,
        BTreeSet::from(["bytes=100-199".to_string(), "bytes=200-299".to_string()])
    );
    assert!(media.iter().all(|r| r.status == 206 && r.bytes_sent == 100));
    for resource in &report.resources {
        let data = std::fs::read(paths.job_dir.join(&resource.relative_path)).unwrap();
        assert_eq!(data.len(), 100);
        let expected_byte = if resource.sequence == 1 { b'B' } else { b'C' };
        assert!(data.iter().all(|b| *b == expected_byte));
    }
    let _ = std::fs::remove_dir_all(&dest);

    // Server ignores Range: abort before consuming the full object.
    server.reset_logs();
    server.ignore_range_once();
    let dest2 = temp_dir("s7-ignore");
    let paths2 = JobPaths::new(&dest2, "s7-ignore").unwrap();
    let storage2 = Storage::open(dest2.join(".kickdl").join("state.sqlite3")).unwrap();
    let ctx2 = DownloadContext::new(DownloadConfig {
        job_concurrency: 1,
        ..test_config()
    })
    .unwrap();
    let err = download_plan(&plan, &paths2, "s7-ignore", Some(&storage2), &ctx2, None)
        .await
        .unwrap_err();
    assert_eq!(err.code, "invalid_byte_range_response");
    assert_eq!(server.media_requests().len(), 1);
    assert_eq!(server.media_requests()[0].status, 200);
    assert_eq!(server.media_requests()[0].bytes_sent, 400);
    let _ = std::fs::remove_dir_all(&dest2);

    // Wrong Content-Range is rejected.
    server.reset_logs();
    server.wrong_content_range_once();
    let dest3 = temp_dir("s7-wrong");
    let paths3 = JobPaths::new(&dest3, "s7-wrong").unwrap();
    let storage3 = Storage::open(dest3.join(".kickdl").join("state.sqlite3")).unwrap();
    let ctx3 = DownloadContext::new(DownloadConfig {
        job_concurrency: 1,
        ..test_config()
    })
    .unwrap();
    let err = download_plan(&plan, &paths3, "s7-wrong", Some(&storage3), &ctx3, None)
        .await
        .unwrap_err();
    assert_eq!(err.code, "invalid_byte_range_response");
    assert_eq!(server.media_requests().len(), 1);
    let _ = std::fs::remove_dir_all(&dest3);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s7_complex_fixture_has_init_discontinuity_and_separate_audio() {
    let server = FixtureServer::start(FixtureConfig::default())
        .await
        .unwrap();
    let http = HttpClient::new(true).unwrap();
    let url = format!("{}/complex/master.m3u8", server.base_url());
    let plan = plan_from_playlist(&http, &url, "best", true, &[])
        .await
        .unwrap();
    assert_eq!(plan.tracks.len(), 2);
    let video = &plan.tracks[0];
    let audio = &plan.tracks[1];
    assert_eq!(video.kind, TrackKind::Video);
    assert_eq!(audio.kind, TrackKind::Audio);
    assert_eq!(video.segments.len(), 3);
    assert_eq!(video.segments[0].sequence, 100);
    assert_eq!(video.segments[2].epoch, 6);
    assert!(video.segments[0].init.is_some());
    assert_eq!(audio.segments[0].sequence, 50);
    assert_eq!(video.duration_us, 11_000_000);
    assert_eq!(audio.duration_us, 11_000_000);
    // 1 shared init + 3 video + 3 audio.
    assert_eq!(plan.resources.len(), 7);
    assert_eq!(plan.resources.iter().filter(|r| r.init).count(), 1);
    let dest = temp_dir("s7-complex");
    let paths = JobPaths::new(&dest, "s7-complex").unwrap();
    let storage = Storage::open(dest.join(".kickdl").join("state.sqlite3")).unwrap();
    let ctx = DownloadContext::new(test_config()).unwrap();
    let report = download_plan(&plan, &paths, "s7-complex", Some(&storage), &ctx, None)
        .await
        .unwrap();
    assert_eq!(report.downloaded_count, 7);
    let paths_requested: BTreeSet<String> = server
        .media_requests()
        .iter()
        .map(|r| r.path.clone())
        .collect();
    assert!(paths_requested.contains("/complex/init.mp4"));
    assert!(paths_requested.contains("/complex/v-100.m4s"));
    assert!(paths_requested.contains("/complex/a-50.aac"));
    assert_eq!(server.media_requests().len(), 7);
    let _ = std::fs::remove_dir_all(&dest);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s7_missing_media_stops_with_typed_error() {
    let server = FixtureServer::start(FixtureConfig::default())
        .await
        .unwrap();
    let http = HttpClient::new(true).unwrap();
    let ranges = vec![TimeRange::new("A", 3_604_000_000, 3_616_000_000)];
    let plan = plan_from_playlist(&http, &server.playlist_url(), "best", false, &ranges)
        .await
        .unwrap();
    server.set_missing_segment(601, true);
    server.reset_logs();
    let dest = temp_dir("s7-missing");
    let paths = JobPaths::new(&dest, "s7-missing").unwrap();
    let storage = Storage::open(dest.join(".kickdl").join("state.sqlite3")).unwrap();
    let ctx = DownloadContext::new(test_config()).unwrap();
    let err = download_plan(&plan, &paths, "s7-missing", Some(&storage), &ctx, None)
        .await
        .unwrap_err();
    assert_eq!(err.code, "not_found");
    let media = server.media_requests();
    assert_eq!(
        media.iter().filter(|r| r.segment == Some(601)).count(),
        1,
        "404 must not retry"
    );
    let _ = std::fs::remove_dir_all(&dest);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s9_retry_backoff_and_bounds() {
    let server = FixtureServer::start(FixtureConfig::default())
        .await
        .unwrap();
    let http = HttpClient::new(true).unwrap();
    let ranges = vec![TimeRange::new("A", 3_600_000_000, 3_606_000_000)];
    let plan = plan_from_playlist(&http, &server.playlist_url(), "best", false, &ranges)
        .await
        .unwrap();

    // Two transient 500 responses then success.
    server.fail_next_media(500, Some("seg-0601"), None);
    server.fail_next_media(500, Some("seg-0601"), None);
    server.reset_logs();
    let dest = temp_dir("s9-retry");
    let paths = JobPaths::new(&dest, "s9-retry").unwrap();
    let storage = Storage::open(dest.join(".kickdl").join("state.sqlite3")).unwrap();
    let ctx = DownloadContext::new(test_config()).unwrap();
    let report = download_plan(&plan, &paths, "s9-retry", Some(&storage), &ctx, None)
        .await
        .unwrap();
    assert_eq!(report.downloaded_count, 1);
    assert_eq!(server.media_requests().len(), 3);
    let _ = std::fs::remove_dir_all(&dest);

    // Persistent 500 stops after 1 + 4 retries.
    server.set_always_status("/vod/media/seg-0601", Some(500));
    server.reset_logs();
    let dest = temp_dir("s9-persistent");
    let paths = JobPaths::new(&dest, "s9-persistent").unwrap();
    let storage = Storage::open(dest.join(".kickdl").join("state.sqlite3")).unwrap();
    let ctx = DownloadContext::new(test_config()).unwrap();
    let err = download_plan(&plan, &paths, "s9-persistent", Some(&storage), &ctx, None)
        .await
        .unwrap_err();
    assert_eq!(err.code, "http_error");
    assert_eq!(server.media_requests().len(), 5);
    server.set_always_status("/vod/media/seg-0601", None);
    let _ = std::fs::remove_dir_all(&dest);

    // 429 with Retry-After is respected.
    server.fail_next_media(429, Some("seg-0601"), Some(1));
    server.reset_logs();
    let dest = temp_dir("s9-429");
    let paths = JobPaths::new(&dest, "s9-429").unwrap();
    let storage = Storage::open(dest.join(".kickdl").join("state.sqlite3")).unwrap();
    let ctx = DownloadContext::new(test_config()).unwrap();
    let start = Instant::now();
    download_plan(&plan, &paths, "s9-429", Some(&storage), &ctx, None)
        .await
        .unwrap();
    assert!(start.elapsed() >= Duration::from_millis(900));
    assert_eq!(server.media_requests().len(), 2);
    let _ = std::fs::remove_dir_all(&dest);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s9_token_expiry_renews_once_or_requests_input() {
    let server = FixtureServer::start(FixtureConfig::default())
        .await
        .unwrap();
    let http = HttpClient::new(true).unwrap();
    let ranges = vec![TimeRange::new("A", 3_600_000_000, 3_606_000_000)];
    let plan = plan_from_playlist(&http, &server.playlist_url(), "best", false, &ranges)
        .await
        .unwrap();

    // One 403 followed by a successful authorized renewal.
    server.fail_next_media(403, Some("seg-0601"), None);
    server.reset_logs();
    let dest = temp_dir("s9-renew");
    let paths = JobPaths::new(&dest, "s9-renew").unwrap();
    let storage = Storage::open(dest.join(".kickdl").join("state.sqlite3")).unwrap();
    let mut ctx = DownloadContext::new(test_config()).unwrap();
    let renewals = Arc::new(AtomicUsize::new(0));
    let renewals_clone = renewals.clone();
    ctx.renewal = Some(Arc::new(move || {
        renewals_clone.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }));
    download_plan(&plan, &paths, "s9-renew", Some(&storage), &ctx, None)
        .await
        .unwrap();
    assert_eq!(renewals.load(Ordering::SeqCst), 1);
    let media = server.media_requests();
    assert_eq!(media.len(), 2);
    assert_eq!(media[0].status, 403);
    assert_eq!(media[1].status, 200);
    let _ = std::fs::remove_dir_all(&dest);

    // Without renewal, 403 requests new input without retrying.
    server.fail_next_media(403, Some("seg-0601"), None);
    server.reset_logs();
    let dest = temp_dir("s9-403");
    let paths = JobPaths::new(&dest, "s9-403").unwrap();
    let storage = Storage::open(dest.join(".kickdl").join("state.sqlite3")).unwrap();
    let ctx = DownloadContext::new(test_config()).unwrap();
    let err = download_plan(&plan, &paths, "s9-403", Some(&storage), &ctx, None)
        .await
        .unwrap_err();
    assert_eq!(err.code, "needs_input");
    assert_eq!(server.media_requests().len(), 1);
    let _ = std::fs::remove_dir_all(&dest);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s9_cancellation_and_low_disk_space() {
    let server = FixtureServer::start(FixtureConfig::default())
        .await
        .unwrap();
    let http = HttpClient::new(true).unwrap();
    let ranges = vec![TimeRange::new("A", 3_600_000_000, 3_606_000_000)];
    let plan = plan_from_playlist(&http, &server.playlist_url(), "best", false, &ranges)
        .await
        .unwrap();

    // Low disk space fails before any media request.
    server.reset_logs();
    let dest = temp_dir("s9-disk");
    let paths = JobPaths::new(&dest, "s9-disk").unwrap();
    let storage = Storage::open(dest.join(".kickdl").join("state.sqlite3")).unwrap();
    let ctx = DownloadContext::new(DownloadConfig {
        allow_loopback_http: true,
        reserve_bytes: u64::MAX,
        ..DownloadConfig::default()
    })
    .unwrap();
    let err = download_plan(&plan, &paths, "s9-disk", Some(&storage), &ctx, None)
        .await
        .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Storage);
    assert!(server.media_requests().is_empty());
    let _ = std::fs::remove_dir_all(&dest);

    // Cancellation stops a blocked request and returns the cancelled error.
    server.stall_after_completed(Some(0));
    server.reset_logs();
    let dest = temp_dir("s9-cancel");
    let paths = JobPaths::new(&dest, "s9-cancel").unwrap();
    let storage = Storage::open(dest.join(".kickdl").join("state.sqlite3")).unwrap();
    let ctx = DownloadContext::new(test_config()).unwrap();
    let cancel = ctx.cancel.clone();
    let job = tokio::spawn({
        let plan = plan.clone();
        async move {
            let ctx_inner = ctx;
            download_plan(&plan, &paths, "s9-cancel", Some(&storage), &ctx_inner, None).await
        }
    });
    tokio::time::sleep(Duration::from_millis(300)).await;
    cancel.cancel();
    let result = tokio::time::timeout(Duration::from_secs(5), job)
        .await
        .expect("cancel must not hang")
        .unwrap();
    let err: AppError = result.unwrap_err();
    assert_eq!(err.kind, ErrorKind::Cancelled);
    server.release_stalled();
    let _ = std::fs::remove_dir_all(&dest);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pause_marker_holds_new_requests_until_removed() {
    let server = FixtureServer::start(FixtureConfig::default())
        .await
        .unwrap();
    let http = HttpClient::new(true).unwrap();
    let ranges = vec![TimeRange::new("A", 3_600_000_000, 3_606_000_000)];
    let plan = plan_from_playlist(&http, &server.playlist_url(), "best", false, &ranges)
        .await
        .unwrap();
    let dest = temp_dir("pause");
    let paths = JobPaths::new(&dest, "pause").unwrap();
    paths.ensure().unwrap();
    let pause_marker = paths.job_dir.join(".pause");
    std::fs::write(&pause_marker, b"pause").unwrap();
    let ctx = DownloadContext::new(test_config()).unwrap();
    let job = tokio::spawn({
        let plan = plan.clone();
        let paths = paths.clone();
        async move { download_plan(&plan, &paths, "pause", None, &ctx, None).await }
    });
    tokio::time::sleep(Duration::from_millis(350)).await;
    assert!(
        server.media_requests().is_empty(),
        "paused job must not start media requests"
    );
    std::fs::remove_file(&pause_marker).unwrap();
    let report = tokio::time::timeout(Duration::from_secs(5), job)
        .await
        .expect("resume must not hang")
        .unwrap()
        .unwrap();
    assert_eq!(report.downloaded_count, 1);
    assert_eq!(server.media_requests().len(), 1);
    let _ = std::fs::remove_dir_all(&dest);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stale_part_files_are_removed_from_owned_job_dir() {
    let server = FixtureServer::start(FixtureConfig::default())
        .await
        .unwrap();
    let http = HttpClient::new(true).unwrap();
    let ranges = vec![TimeRange::new("A", 3_600_000_000, 3_606_000_000)];
    let plan = plan_from_playlist(&http, &server.playlist_url(), "best", false, &ranges)
        .await
        .unwrap();
    assert_eq!(plan.resources.len(), 1);
    let dest = temp_dir("stale-part");
    let paths = JobPaths::new(&dest, "stale-part").unwrap();
    paths.ensure().unwrap();
    let stale = paths.resources_dir.join(".stale.123.part");
    let keep = paths.resources_dir.join("keep.txt");
    std::fs::write(&stale, b"partial").unwrap();
    std::fs::write(&keep, b"keep").unwrap();
    let ctx = DownloadContext::new(test_config()).unwrap();
    let report = download_plan(&plan, &paths, "stale-part", None, &ctx, None)
        .await
        .unwrap();
    assert_eq!(report.downloaded_count, 1);
    assert!(!stale.exists(), "stale .part file must be removed");
    assert!(keep.exists(), "non-part files must be kept");
    let _ = std::fs::remove_dir_all(&dest);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn redirects_are_revalidated_before_following() {
    let server = FixtureServer::start(FixtureConfig::default())
        .await
        .unwrap();
    let http = HttpClient::new(true).unwrap();
    let cancel = tokio_util::sync::CancellationToken::new();

    let (body, final_url) = http
        .fetch_playlist(&format!("{}/redirect/playlist", server.base_url()), &cancel)
        .await
        .unwrap();
    assert!(body.starts_with(b"#EXTM3U"));
    assert!(final_url.ends_with("/vod.m3u8"));

    for route in ["unsafe-http", "unsafe-private"] {
        let err = http
            .get_bytes(&format!("{}/redirect/{route}", server.base_url()))
            .await
            .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Network);
        assert!(!err.message.contains("secret-redirect-token"));
        assert!(!format!("{err:?}").contains("secret-redirect-token"));
    }
    let paths: Vec<String> = server.requests().into_iter().map(|r| r.path).collect();
    assert!(paths.iter().any(|p| p == "/redirect/playlist"));
    assert!(paths.iter().any(|p| p == "/redirect/unsafe-http"));
    assert!(paths.iter().any(|p| p == "/redirect/unsafe-private"));
    assert!(!paths.iter().any(|p| p.contains("secret")));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s5_resume_after_650_verified_and_corrupt_file() {
    let config = FixtureConfig {
        allowed_segments: Some(vec![(601, 1200), (1501, 1800)]),
        ..Default::default()
    };
    let server = FixtureServer::start(config).await.unwrap();
    let http = HttpClient::new(true).unwrap();
    let ranges = vec![
        TimeRange::new("A", 3_600_000_000, 7_200_000_000),
        TimeRange::new("B", 9_000_000_000, 10_800_000_000),
    ];
    let plan = plan_from_playlist(&http, &server.playlist_url(), "best", false, &ranges)
        .await
        .unwrap();
    let dest = temp_dir("s5");
    let paths = JobPaths::new(&dest, "s5").unwrap();
    let storage = Storage::open(dest.join(".kickdl").join("state.sqlite3")).unwrap();

    // Stall after 650 completed media responses, then cancel (simulates a
    // process kill with no transfers still in flight).
    server.stall_after_completed(Some(650));
    server.reset_logs();
    let ctx = DownloadContext::new(DownloadConfig {
        job_concurrency: 1,
        ..test_config()
    })
    .unwrap();
    let cancel = ctx.cancel.clone();
    let dest_for_task = dest.clone();
    let job = tokio::spawn({
        let plan = plan.clone();
        let paths = paths.clone();
        async move {
            let db = Storage::open(dest_for_task.join(".kickdl").join("state.sqlite3")).unwrap();
            download_plan(&plan, &paths, "s5", Some(&db), &ctx, None).await
        }
    });
    loop {
        if server.completed_media_count() >= 650 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    cancel.cancel();
    let first = tokio::time::timeout(Duration::from_secs(5), job)
        .await
        .unwrap()
        .unwrap();
    assert!(first.is_err());
    server.release_stalled();
    tokio::time::sleep(Duration::from_millis(200)).await;
    server.reset_logs();
    // Also reset logs to remove any stalled retry requests.
    let verified_records = storage.list_resources("s5").await.unwrap();
    assert_eq!(verified_records.len(), 650);

    // Corrupt one verified file before the second run.
    let corrupt = &verified_records[0];
    let corrupt_path = paths.job_dir.join(&corrupt.relative_path);
    let original = std::fs::read(&corrupt_path).unwrap();
    let mut corrupted = original.clone();
    if let Some(last) = corrupted.last_mut() {
        *last = last.wrapping_add(1);
    }
    std::fs::write(&corrupt_path, corrupted).unwrap();

    server.stall_after_completed(None);
    server.reset_logs();
    let ctx2 = DownloadContext::new(test_config()).unwrap();
    let storage2 = Storage::open(dest.join(".kickdl").join("state.sqlite3")).unwrap();
    let report = download_plan(&plan, &paths, "s5", Some(&storage2), &ctx2, None)
        .await
        .unwrap();
    assert_eq!(report.reused_count, 649);
    assert_eq!(report.downloaded_count, 251);
    assert_eq!(server.media_requests().len(), 251);
    let sequences: BTreeSet<u64> = media_sequences(&server.media_requests());
    assert_eq!(sequences.len(), 251);

    // Corrupt one file after completion: the next run refetches only it.
    let completed = storage2.list_resources("s5").await.unwrap();
    assert_eq!(completed.len(), 900);
    let target = completed
        .iter()
        .find(|r| r.resource_key != corrupt.resource_key)
        .unwrap();
    let target_path = paths.job_dir.join(&target.relative_path);
    let mut bytes = std::fs::read(&target_path).unwrap();
    bytes[0] = bytes[0].wrapping_add(7);
    std::fs::write(&target_path, bytes).unwrap();
    server.reset_logs();
    let ctx3 = DownloadContext::new(test_config()).unwrap();
    let report3 = download_plan(&plan, &paths, "s5", Some(&storage2), &ctx3, None)
        .await
        .unwrap();
    assert_eq!(report3.reused_count, 899);
    assert_eq!(report3.downloaded_count, 1);
    assert_eq!(server.media_requests().len(), 1);
    let _ = std::fs::remove_dir_all(&dest);
}
