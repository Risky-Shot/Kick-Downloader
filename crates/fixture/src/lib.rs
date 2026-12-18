//! Deterministic loopback HTTP fixture server and generated media helpers.
//!
//! The fixture records method, path, Range header, status and bytes sent for
//! every request. Tests can deny segments outside the expected ranges so a
//! forbidden request fails even if the client ignores the response.

use std::collections::{HashMap, HashSet, VecDeque};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::extract::{Path as AxumPath, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use serde::Serialize;
use tokio::sync::watch;

#[derive(Debug, Clone, Serialize)]
pub struct RequestLog {
    pub method: String,
    pub path: String,
    pub range: Option<String>,
    pub status: u16,
    pub bytes_sent: u64,
    pub media: bool,
    pub playlist: bool,
    pub segment: Option<u64>,
}

#[derive(Debug, Clone)]
pub enum MediaSource {
    Synthetic,
    /// Cyclic real media files. Segment N uses files[(N-1) % files.len()].
    Cyclic(Vec<(String, Vec<u8>, String)>),
}

impl MediaSource {
    pub fn from_directory(dir: &Path, extensions: &[&str]) -> std::io::Result<Self> {
        let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| {
                p.extension()
                    .and_then(|e| e.to_str())
                    .map(|e| extensions.contains(&e.to_ascii_lowercase().as_str()))
                    .unwrap_or(false)
            })
            .collect();
        entries.sort();
        let mut files = Vec::new();
        for path in entries {
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("ts")
                .to_ascii_lowercase();
            let bytes = std::fs::read(&path)?;
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| "segment.ts".to_string());
            files.push((name, bytes, ext));
        }
        Ok(MediaSource::Cyclic(files))
    }
}

#[derive(Debug, Clone)]
pub struct FixtureConfig {
    /// Segment durations in microseconds. Default is 2400 segments of 6 s.
    pub durations_us: Vec<u64>,
    pub media_sequence: u64,
    pub media: MediaSource,
    /// If set, media segments outside these inclusive one-based ranges get 403.
    pub allowed_segments: Option<Vec<(u64, u64)>>,
    /// Extra files served at /files/{name} for direct MP4 and local tests.
    pub extra_files: Vec<(String, Vec<u8>)>,
    /// Real media bytes served with HTTP byte ranges at /byterange/all.ts,
    /// described by /byterange/playlist.m3u8.
    pub byte_range_media: Option<ByteRangeMedia>,
}

#[derive(Debug, Clone)]
pub struct ByteRangeSegment {
    pub offset: u64,
    pub length: u64,
    pub duration_us: u64,
}

#[derive(Debug, Clone)]
pub struct ByteRangeMedia {
    pub bytes: Vec<u8>,
    pub segments: Vec<ByteRangeSegment>,
}

impl Default for FixtureConfig {
    fn default() -> Self {
        Self {
            durations_us: vec![6_000_000; 2400],
            media_sequence: 1,
            media: MediaSource::Synthetic,
            allowed_segments: None,
            extra_files: Vec::new(),
            byte_range_media: None,
        }
    }
}

impl FixtureConfig {
    pub fn seven_second_fixture(media: MediaSource) -> Self {
        let mut durations = vec![7_000_000u64; 2057];
        durations.push(1_000_000);
        Self {
            durations_us: durations,
            media_sequence: 1,
            media,
            allowed_segments: None,
            extra_files: Vec::new(),
            byte_range_media: None,
        }
    }
}

#[derive(Debug, Clone)]
struct Fault {
    match_substring: Option<String>,
    status: u16,
    retry_after_secs: Option<u64>,
}

struct FixtureState {
    config: FixtureConfig,
    requests: Mutex<Vec<RequestLog>>,
    faults: Mutex<VecDeque<Fault>>,
    always_status: Mutex<HashMap<String, u16>>,
    missing_segments: Mutex<HashSet<u64>>,
    ignore_range_once: AtomicBool,
    wrong_content_range_once: AtomicBool,
    stall_after_completed: AtomicU64,
    stall_enabled: AtomicBool,
    gate: watch::Sender<bool>,
    completed_media: AtomicU64,
    stall_issued: AtomicU64,
    denied_media: AtomicU64,
}

impl FixtureState {
    fn record(&self, log: RequestLog) {
        self.requests
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(log);
    }

    fn take_fault(&self, path: &str) -> Option<Fault> {
        let mut faults = self.faults.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(front) = faults.front() {
            let matches = front
                .match_substring
                .as_ref()
                .map(|s| path.contains(s))
                .unwrap_or(true);
            if matches {
                return faults.pop_front();
            }
        }
        None
    }

    fn always_status_for(&self, path: &str) -> Option<u16> {
        self.always_status
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .find(|(k, _)| path.contains(k.as_str()))
            .map(|(_, v)| *v)
    }

    fn segment_allowed(&self, segment: u64) -> bool {
        match &self.config.allowed_segments {
            None => true,
            Some(ranges) => ranges
                .iter()
                .any(|(start, end)| segment >= *start && segment <= *end),
        }
    }

    fn playlist_text(&self) -> String {
        let mut text = String::from("#EXTM3U\n#EXT-X-VERSION:7\n#EXT-X-TARGETDURATION:");
        let max_dur = self
            .config
            .durations_us
            .iter()
            .copied()
            .max()
            .unwrap_or(6_000_000);
        text.push_str(&format!("{}\n", max_dur.div_ceil(1_000_000).max(1)));
        if self.config.media_sequence != 0 {
            text.push_str(&format!(
                "#EXT-X-MEDIA-SEQUENCE:{}\n",
                self.config.media_sequence
            ));
        }
        for (i, dur) in self.config.durations_us.iter().enumerate() {
            let n = i + 1;
            text.push_str(&format!(
                "#EXTINF:{}.{:06},\nmedia/seg-{:04}.ts\n",
                dur / 1_000_000,
                dur % 1_000_000,
                n
            ));
        }
        text.push_str("#EXT-X-ENDLIST\n");
        text
    }

    fn master_text(&self) -> String {
        "#EXTM3U\n#EXT-X-VERSION:7\n#EXT-X-STREAM-INF:BANDWIDTH=1200000,RESOLUTION=640x360,CODECS=\"avc1.4d401f,mp4a.40.2\"\nvod/media.m3u8\n".to_string()
    }
}

pub struct FixtureServer {
    addr: SocketAddr,
    state: Arc<FixtureState>,
    shutdown: Option<tokio::sync::oneshot::Sender<()>>,
    join: Option<tokio::task::JoinHandle<()>>,
}

impl FixtureServer {
    pub async fn start(config: FixtureConfig) -> std::io::Result<Self> {
        Self::start_on_port(config, 0).await
    }

    pub async fn start_on_port(config: FixtureConfig, port: u16) -> std::io::Result<Self> {
        let (gate_tx, _gate_rx) = watch::channel(false);
        let state = Arc::new(FixtureState {
            config,
            requests: Mutex::new(Vec::new()),
            faults: Mutex::new(VecDeque::new()),
            always_status: Mutex::new(HashMap::new()),
            missing_segments: Mutex::new(HashSet::new()),
            ignore_range_once: AtomicBool::new(false),
            wrong_content_range_once: AtomicBool::new(false),
            stall_after_completed: AtomicU64::new(0),
            stall_enabled: AtomicBool::new(false),
            gate: gate_tx,
            completed_media: AtomicU64::new(0),
            stall_issued: AtomicU64::new(0),
            denied_media: AtomicU64::new(0),
        });
        let app = Router::new()
            .route("/vod.m3u8", get(master_handler))
            .route("/vod/media.m3u8", get(media_playlist_handler))
            .route("/vod/media/:filename", get(segment_handler))
            .route("/bytes/playlist.m3u8", get(bytes_playlist_handler))
            .route("/bytes/all.bin", get(bytes_all_handler))
            .route("/byterange/playlist.m3u8", get(byte_range_playlist_handler))
            .route("/byterange/all.ts", get(byte_range_all_handler))
            .route("/complex/master.m3u8", get(complex_master_handler))
            .route("/complex/video.m3u8", get(complex_video_handler))
            .route("/complex/audio.m3u8", get(complex_audio_handler))
            .route("/complex/:name", get(complex_media_handler))
            .route("/files/:name", get(extra_file_handler))
            .route("/redirect/playlist", get(redirect_playlist_handler))
            .route("/redirect/unsafe-http", get(redirect_unsafe_http_handler))
            .route(
                "/redirect/unsafe-private",
                get(redirect_unsafe_private_handler),
            )
            .fallback(fallback_handler)
            .with_state(state.clone());
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await?;
        let addr = listener.local_addr()?;
        let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel::<()>();
        let join = tokio::spawn(async move {
            let _ = axum::serve(listener, app)
                .with_graceful_shutdown(async move {
                    let _ = shutdown_rx.await;
                })
                .await;
        });
        Ok(Self {
            addr,
            state,
            shutdown: Some(shutdown_tx),
            join: Some(join),
        })
    }

    pub fn base_url(&self) -> String {
        format!("http://{}", self.addr)
    }

    pub fn playlist_url(&self) -> String {
        format!("{}/vod.m3u8", self.base_url())
    }

    pub fn media_playlist_url(&self) -> String {
        format!("{}/vod/media.m3u8", self.base_url())
    }

    pub fn requests(&self) -> Vec<RequestLog> {
        self.state
            .requests
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    pub fn reset_logs(&self) {
        self.state
            .requests
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clear();
        self.state.completed_media.store(0, Ordering::SeqCst);
        self.state.stall_issued.store(0, Ordering::SeqCst);
    }

    pub fn media_requests(&self) -> Vec<RequestLog> {
        self.requests().into_iter().filter(|r| r.media).collect()
    }

    pub fn playlist_requests(&self) -> Vec<RequestLog> {
        self.requests().into_iter().filter(|r| r.playlist).collect()
    }

    pub fn completed_media_count(&self) -> u64 {
        self.state.completed_media.load(Ordering::SeqCst)
    }

    pub fn denied_media_count(&self) -> u64 {
        self.state.denied_media.load(Ordering::SeqCst)
    }

    pub fn fail_next_media(
        &self,
        status: u16,
        match_substring: Option<&str>,
        retry_after_secs: Option<u64>,
    ) {
        self.state
            .faults
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push_back(Fault {
                match_substring: match_substring.map(str::to_string),
                status,
                retry_after_secs,
            });
    }

    pub fn set_always_status(&self, path_substring: &str, status: Option<u16>) {
        let mut map = self
            .state
            .always_status
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        match status {
            Some(s) => {
                map.insert(path_substring.to_string(), s);
            }
            None => {
                map.remove(path_substring);
            }
        }
    }

    pub fn set_missing_segment(&self, segment: u64, missing: bool) {
        let mut set = self
            .state
            .missing_segments
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if missing {
            set.insert(segment);
        } else {
            set.remove(&segment);
        }
    }

    pub fn ignore_range_once(&self) {
        self.state.ignore_range_once.store(true, Ordering::SeqCst);
    }

    pub fn wrong_content_range_once(&self) {
        self.state
            .wrong_content_range_once
            .store(true, Ordering::SeqCst);
    }

    /// After `completed` media responses, further media requests wait until
    /// `release_stalled` is called.
    pub fn stall_after_completed(&self, completed: Option<u64>) {
        match completed {
            Some(n) => {
                self.state.stall_after_completed.store(n, Ordering::SeqCst);
                self.state.stall_issued.store(0, Ordering::SeqCst);
                self.state.stall_enabled.store(true, Ordering::SeqCst);
                let _ = self.state.gate.send(false);
            }
            None => {
                self.state.stall_enabled.store(false, Ordering::SeqCst);
                let _ = self.state.gate.send(true);
            }
        }
    }

    pub fn release_stalled(&self) {
        self.state.stall_enabled.store(false, Ordering::SeqCst);
        let _ = self.state.gate.send(true);
    }
}

impl Drop for FixtureServer {
    fn drop(&mut self) {
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
        }
        if let Some(join) = self.join.take() {
            join.abort();
        }
    }
}

fn text_response(status: StatusCode, body: String) -> Response {
    Response::builder()
        .status(status)
        .header("content-type", "application/vnd.apple.mpegurl")
        .header("access-control-allow-origin", "*")
        .body(Body::from(body))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

async fn master_handler(State(state): State<Arc<FixtureState>>) -> Response {
    let status = fail_for_playlist(&state, "/vod.m3u8").unwrap_or(StatusCode::OK);
    state.record(RequestLog {
        method: "GET".into(),
        path: "/vod.m3u8".into(),
        range: None,
        status: status.as_u16(),
        bytes_sent: 0,
        media: false,
        playlist: true,
        segment: None,
    });
    if status != StatusCode::OK {
        return text_response(status, String::new());
    }
    text_response(StatusCode::OK, state.master_text())
}

fn fail_for_playlist(state: &FixtureState, path: &str) -> Option<StatusCode> {
    if let Some(code) = state.always_status_for(path) {
        return StatusCode::from_u16(code).ok();
    }
    if let Some(fault) = state.take_fault(path) {
        return StatusCode::from_u16(fault.status).ok();
    }
    None
}

async fn media_playlist_handler(State(state): State<Arc<FixtureState>>) -> Response {
    let path = "/vod/media.m3u8";
    let status = fail_for_playlist(&state, path).unwrap_or(StatusCode::OK);
    let body = if status == StatusCode::OK {
        state.playlist_text()
    } else {
        String::new()
    };
    state.record(RequestLog {
        method: "GET".into(),
        path: path.into(),
        range: None,
        status: status.as_u16(),
        bytes_sent: body.len() as u64,
        media: false,
        playlist: true,
        segment: None,
    });
    text_response(status, body)
}

fn parse_segment_name(name: &str) -> Option<u64> {
    let stem = name.strip_prefix("seg-")?.strip_suffix(".ts")?;
    stem.parse::<u64>().ok()
}

async fn segment_handler(
    State(state): State<Arc<FixtureState>>,
    AxumPath(filename): AxumPath<String>,
) -> Response {
    let path = format!("/vod/media/{filename}");
    let segment = parse_segment_name(&filename);
    let result = serve_media(&state, &path, segment, None, true).await;
    record_media_result(&state, &path, None, segment, result)
}

struct ServedMedia {
    status: StatusCode,
    body: Vec<u8>,
    headers: Vec<(&'static str, String)>,
    completed: bool,
}

async fn serve_media(
    state: &FixtureState,
    path: &str,
    segment: Option<u64>,
    range_header: Option<&str>,
    fixture_segment: bool,
) -> ServedMedia {
    if state.stall_enabled.load(Ordering::SeqCst) {
        let threshold = state.stall_after_completed.load(Ordering::SeqCst);
        loop {
            if !state.stall_enabled.load(Ordering::SeqCst) {
                break;
            }
            let mut issued = false;
            let mut current = state.stall_issued.load(Ordering::SeqCst);
            loop {
                if current >= threshold {
                    break;
                }
                match state.stall_issued.compare_exchange(
                    current,
                    current + 1,
                    Ordering::SeqCst,
                    Ordering::SeqCst,
                ) {
                    Ok(_) => {
                        issued = true;
                        break;
                    }
                    Err(actual) => current = actual,
                }
            }
            if issued {
                break;
            }
            let mut rx = state.gate.subscribe();
            while !*rx.borrow() {
                if rx.changed().await.is_err() {
                    break;
                }
            }
            if !state.stall_enabled.load(Ordering::SeqCst) {
                break;
            }
        }
    }
    if let Some(code) = state.always_status_for(path) {
        let status = StatusCode::from_u16(code).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        return ServedMedia {
            status,
            body: Vec::new(),
            headers: Vec::new(),
            completed: true,
        };
    }
    if let Some(fault) = state.take_fault(path) {
        let status =
            StatusCode::from_u16(fault.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        let mut headers = Vec::new();
        if let Some(secs) = fault.retry_after_secs {
            headers.push(("retry-after", secs.to_string()));
        }
        return ServedMedia {
            status,
            body: Vec::new(),
            headers,
            completed: true,
        };
    }
    if fixture_segment {
        if let Some(seg) = segment {
            if state
                .missing_segments
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .contains(&seg)
            {
                return ServedMedia {
                    status: StatusCode::NOT_FOUND,
                    body: Vec::new(),
                    headers: Vec::new(),
                    completed: true,
                };
            }
            if !state.segment_allowed(seg) {
                state.denied_media.fetch_add(1, Ordering::SeqCst);
                return ServedMedia {
                    status: StatusCode::FORBIDDEN,
                    body: Vec::new(),
                    headers: Vec::new(),
                    completed: true,
                };
            }
            if seg == 0 || seg as usize > state.config.durations_us.len() {
                return ServedMedia {
                    status: StatusCode::NOT_FOUND,
                    body: Vec::new(),
                    headers: Vec::new(),
                    completed: true,
                };
            }
        }
    }
    let (body, content_type) = match &state.config.media {
        MediaSource::Synthetic => {
            let segment = segment.unwrap_or(0);
            (
                format!("synthetic media segment {segment} for kickdl fixture\n").into_bytes(),
                "video/mp2t".to_string(),
            )
        }
        MediaSource::Cyclic(files) => {
            if files.is_empty() {
                return ServedMedia {
                    status: StatusCode::NOT_FOUND,
                    body: Vec::new(),
                    headers: Vec::new(),
                    completed: true,
                };
            }
            let segment = segment.unwrap_or(1);
            let idx = ((segment.saturating_sub(1)) as usize) % files.len();
            let (name, bytes, ext) = &files[idx];
            let ctype = match ext.as_str() {
                "ts" => "video/mp2t",
                "mp4" | "m4s" => "video/mp4",
                "aac" => "audio/aac",
                _ => "application/octet-stream",
            }
            .to_string();
            let _ = name;
            (bytes.clone(), ctype)
        }
    };
    match range_header {
        Some(header) => {
            let parsed = parse_range_header(header, body.len() as u64);
            match parsed {
                Some((start, end)) => {
                    let ignore = state.ignore_range_once.swap(false, Ordering::SeqCst);
                    let wrong = state.wrong_content_range_once.swap(false, Ordering::SeqCst);
                    if ignore {
                        return ServedMedia {
                            status: StatusCode::OK,
                            body,
                            headers: vec![("content-type", content_type)],
                            completed: true,
                        };
                    }
                    let slice = body
                        .get(start as usize..=end as usize)
                        .map(|s| s.to_vec())
                        .unwrap_or_default();
                    let content_range = if wrong {
                        format!("bytes {}-{}/{}", start + 1, end + 1, body.len())
                    } else {
                        format!("bytes {}-{}/{}", start, end, body.len())
                    };
                    ServedMedia {
                        status: StatusCode::PARTIAL_CONTENT,
                        body: slice,
                        headers: vec![
                            ("content-type", content_type),
                            ("content-range", content_range),
                        ],
                        completed: true,
                    }
                }
                None => ServedMedia {
                    status: StatusCode::RANGE_NOT_SATISFIABLE,
                    body: Vec::new(),
                    headers: vec![("content-range", format!("bytes */{}", body.len()))],
                    completed: true,
                },
            }
        }
        None => ServedMedia {
            status: StatusCode::OK,
            body,
            headers: vec![("content-type", content_type)],
            completed: true,
        },
    }
}

fn parse_range_header(header: &str, total: u64) -> Option<(u64, u64)> {
    let spec = header.trim().strip_prefix("bytes=")?;
    let (start_text, end_text) = spec.split_once('-')?;
    let start: u64 = start_text.parse().ok()?;
    let end: u64 = if end_text.is_empty() {
        total.checked_sub(1)?
    } else {
        end_text.parse().ok()?
    };
    if start > end || end >= total {
        return None;
    }
    Some((start, end))
}

fn record_media_result(
    state: &FixtureState,
    path: &str,
    range: Option<String>,
    segment: Option<u64>,
    served: ServedMedia,
) -> Response {
    let status = served.status;
    let len = served.body.len() as u64;
    state.record(RequestLog {
        method: "GET".into(),
        path: path.to_string(),
        range,
        status: status.as_u16(),
        bytes_sent: len,
        media: true,
        playlist: false,
        segment,
    });
    if served.completed && status.is_success() {
        state.completed_media.fetch_add(1, Ordering::SeqCst);
    }
    let mut builder = Response::builder()
        .status(status)
        .header("access-control-allow-origin", "*");
    for (k, v) in served.headers {
        builder = builder.header(k, v);
    }
    builder
        .body(Body::from(served.body))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

async fn bytes_playlist_handler(State(_state): State<Arc<FixtureState>>) -> Response {
    // Four 100-byte segments in one resource with explicit byte ranges.
    let mut text = String::from(
        "#EXTM3U\n#EXT-X-VERSION:4\n#EXT-X-TARGETDURATION:2\n#EXT-X-PLAYLIST-TYPE:VOD\n",
    );
    for i in 0..4u64 {
        text.push_str(&format!(
            "#EXTINF:2.0,\n#EXT-X-BYTERANGE:100@{}\nall.bin\n",
            i * 100
        ));
    }
    text.push_str("#EXT-X-ENDLIST\n");
    text_response(StatusCode::OK, text)
}

async fn bytes_all_handler(State(state): State<Arc<FixtureState>>, headers: HeaderMap) -> Response {
    let path = "/bytes/all.bin";
    let range_header = headers
        .get("range")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    // Build 4 distinct 100-byte blocks.
    let mut body = Vec::with_capacity(400);
    for i in 0..4u8 {
        body.extend(std::iter::repeat_n(b'A' + i, 100));
    }
    let (status, out, extra) = match &range_header {
        Some(header) => {
            if state.ignore_range_once.swap(false, Ordering::SeqCst) {
                (StatusCode::OK, body, Vec::new())
            } else {
                let parsed = parse_range_header(header, body.len() as u64);
                match parsed {
                    Some((start, end)) => {
                        let slice = body[start as usize..=end as usize].to_vec();
                        let cr = if state.wrong_content_range_once.swap(false, Ordering::SeqCst) {
                            format!("bytes {}-{}/{}", start + 1, end + 1, body.len())
                        } else {
                            format!("bytes {}-{}/{}", start, end, body.len())
                        };
                        (
                            StatusCode::PARTIAL_CONTENT,
                            slice,
                            vec![("content-range", cr)],
                        )
                    }
                    None => (
                        StatusCode::RANGE_NOT_SATISFIABLE,
                        Vec::new(),
                        vec![("content-range", format!("bytes */{}", body.len()))],
                    ),
                }
            }
        }
        None => (StatusCode::OK, body, Vec::new()),
    };
    let len = out.len() as u64;
    state.record(RequestLog {
        method: "GET".into(),
        path: path.into(),
        range: range_header,
        status: status.as_u16(),
        bytes_sent: len,
        media: true,
        playlist: false,
        segment: None,
    });
    let mut builder = Response::builder()
        .status(status)
        .header("access-control-allow-origin", "*");
    for (k, v) in extra {
        builder = builder.header(k, v);
    }
    builder
        .body(Body::from(out))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

async fn byte_range_playlist_handler(State(state): State<Arc<FixtureState>>) -> Response {
    let path = "/byterange/playlist.m3u8";
    let status =
        fail_for_playlist(&state, path).unwrap_or(if state.config.byte_range_media.is_some() {
            StatusCode::OK
        } else {
            StatusCode::NOT_FOUND
        });
    let body = match (status, &state.config.byte_range_media) {
        (StatusCode::OK, Some(media)) => {
            let max_dur = media
                .segments
                .iter()
                .map(|s| s.duration_us)
                .max()
                .unwrap_or(6_000_000);
            let mut text = String::from("#EXTM3U\n#EXT-X-VERSION:7\n#EXT-X-TARGETDURATION:");
            text.push_str(&format!(
                "{}\n#EXT-X-PLAYLIST-TYPE:VOD\n",
                max_dur.div_ceil(1_000_000).max(1)
            ));
            if state.config.media_sequence != 0 {
                text.push_str(&format!(
                    "#EXT-X-MEDIA-SEQUENCE:{}\n",
                    state.config.media_sequence
                ));
            }
            for segment in &media.segments {
                text.push_str(&format!(
                    "#EXTINF:{}.{:06},\n#EXT-X-BYTERANGE:{}@{}\nall.ts\n",
                    segment.duration_us / 1_000_000,
                    segment.duration_us % 1_000_000,
                    segment.length,
                    segment.offset
                ));
            }
            text.push_str("#EXT-X-ENDLIST\n");
            text
        }
        _ => String::new(),
    };
    state.record(RequestLog {
        method: "GET".into(),
        path: path.into(),
        range: None,
        status: status.as_u16(),
        bytes_sent: body.len() as u64,
        media: false,
        playlist: true,
        segment: None,
    });
    text_response(status, body)
}

async fn byte_range_all_handler(
    State(state): State<Arc<FixtureState>>,
    headers: HeaderMap,
) -> Response {
    let path = "/byterange/all.ts";
    let range_header = headers
        .get("range")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let Some(media) = &state.config.byte_range_media else {
        let served = ServedMedia {
            status: StatusCode::NOT_FOUND,
            body: Vec::new(),
            headers: Vec::new(),
            completed: true,
        };
        return record_media_result(&state, path, range_header, None, served);
    };
    let total = media.bytes.len() as u64;
    let served = match &range_header {
        Some(header) => match parse_range_header(header, total) {
            Some((start, end)) => ServedMedia {
                status: StatusCode::PARTIAL_CONTENT,
                body: media.bytes[start as usize..=end as usize].to_vec(),
                headers: vec![
                    ("content-type", "video/mp2t".to_string()),
                    ("content-range", format!("bytes {start}-{end}/{total}")),
                ],
                completed: true,
            },
            None => ServedMedia {
                status: StatusCode::RANGE_NOT_SATISFIABLE,
                body: Vec::new(),
                headers: vec![("content-range", format!("bytes */{total}"))],
                completed: true,
            },
        },
        None => ServedMedia {
            status: StatusCode::OK,
            body: media.bytes.clone(),
            headers: vec![("content-type", "video/mp2t".to_string())],
            completed: true,
        },
    };
    record_media_result(&state, path, range_header, None, served)
}

async fn complex_master_handler(State(_state): State<Arc<FixtureState>>) -> Response {
    let text = "#EXTM3U\n#EXT-X-VERSION:7\n\
        #EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"aud\",NAME=\"main\",DEFAULT=YES,URI=\"audio.m3u8\"\n\
        #EXT-X-STREAM-INF:BANDWIDTH=900000,RESOLUTION=320x180,CODECS=\"avc1.4d401f,mp4a.40.2\",AUDIO=\"aud\"\n\
        video.m3u8\n";
    text_response(StatusCode::OK, text.to_string())
}

async fn complex_video_handler(State(_state): State<Arc<FixtureState>>) -> Response {
    let text = "#EXTM3U\n#EXT-X-VERSION:7\n#EXT-X-TARGETDURATION:4\n#EXT-X-PLAYLIST-TYPE:VOD\n\
        #EXT-X-MEDIA-SEQUENCE:100\n#EXT-X-DISCONTINUITY-SEQUENCE:5\n\
        #EXT-X-MAP:URI=\"init.mp4\"\n\
        #EXTINF:3.5,\nv-100.m4s\n\
        #EXTINF:3.5,\nv-101.m4s\n\
        #EXT-X-DISCONTINUITY\n\
        #EXTINF:4.0,\nv-102.m4s\n\
        #EXT-X-ENDLIST\n";
    text_response(StatusCode::OK, text.to_string())
}

async fn complex_audio_handler(State(_state): State<Arc<FixtureState>>) -> Response {
    let text = "#EXTM3U\n#EXT-X-VERSION:7\n#EXT-X-TARGETDURATION:4\n#EXT-X-PLAYLIST-TYPE:VOD\n\
        #EXT-X-MEDIA-SEQUENCE:50\n\
        #EXTINF:4.0,\na-50.aac\n\
        #EXTINF:3.5,\na-51.aac\n\
        #EXTINF:3.5,\na-52.aac\n\
        #EXT-X-ENDLIST\n";
    text_response(StatusCode::OK, text.to_string())
}

async fn complex_media_handler(
    State(state): State<Arc<FixtureState>>,
    AxumPath(name): AxumPath<String>,
) -> Response {
    let path = format!("/complex/{name}");
    let body = format!("complex media {name}\n");
    state.record(RequestLog {
        method: "GET".into(),
        path,
        range: None,
        status: 200,
        bytes_sent: body.len() as u64,
        media: true,
        playlist: false,
        segment: None,
    });
    state.completed_media.fetch_add(1, Ordering::SeqCst);
    Response::builder()
        .status(StatusCode::OK)
        .header("content-type", "application/octet-stream")
        .header("access-control-allow-origin", "*")
        .body(Body::from(body))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

async fn extra_file_handler(
    State(state): State<Arc<FixtureState>>,
    AxumPath(name): AxumPath<String>,
) -> Response {
    let path = format!("/files/{name}");
    let found = state
        .config
        .extra_files
        .iter()
        .find(|(n, _)| n == &name || format!("/{n}") == name);
    match found {
        Some((_, bytes)) => {
            state.record(RequestLog {
                method: "GET".into(),
                path,
                range: None,
                status: 200,
                bytes_sent: bytes.len() as u64,
                media: true,
                playlist: false,
                segment: None,
            });
            state.completed_media.fetch_add(1, Ordering::SeqCst);
            Response::builder()
                .status(StatusCode::OK)
                .header("content-type", "video/mp4")
                .header("access-control-allow-origin", "*")
                .body(Body::from(bytes.clone()))
                .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
        }
        None => {
            state.record(RequestLog {
                method: "GET".into(),
                path,
                range: None,
                status: 404,
                bytes_sent: 0,
                media: true,
                playlist: false,
                segment: None,
            });
            StatusCode::NOT_FOUND.into_response()
        }
    }
}

fn redirect_response(location: &str) -> Response {
    Response::builder()
        .status(StatusCode::FOUND)
        .header("location", location)
        .header("access-control-allow-origin", "*")
        .body(Body::empty())
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

fn record_redirect(state: &FixtureState, path: &str) {
    state.record(RequestLog {
        method: "GET".into(),
        path: path.into(),
        range: None,
        status: 302,
        bytes_sent: 0,
        media: false,
        playlist: false,
        segment: None,
    });
}

async fn redirect_playlist_handler(State(state): State<Arc<FixtureState>>) -> Response {
    record_redirect(&state, "/redirect/playlist");
    redirect_response("/vod.m3u8")
}

async fn redirect_unsafe_http_handler(State(state): State<Arc<FixtureState>>) -> Response {
    record_redirect(&state, "/redirect/unsafe-http");
    redirect_response("http://example.com/vod.m3u8?token=secret-redirect-token")
}

async fn redirect_unsafe_private_handler(State(state): State<Arc<FixtureState>>) -> Response {
    record_redirect(&state, "/redirect/unsafe-private");
    redirect_response("https://10.0.0.1/vod.m3u8?token=secret-redirect-token")
}

async fn fallback_handler(
    State(state): State<Arc<FixtureState>>,
    method: axum::http::Method,
    uri: axum::http::Uri,
) -> Response {
    let path = uri.path().to_string();
    let range = uri.query().map(str::to_string);
    state.record(RequestLog {
        method: method.to_string(),
        path,
        range,
        status: 404,
        bytes_sent: 0,
        media: false,
        playlist: false,
        segment: None,
    });
    StatusCode::NOT_FOUND.into_response()
}

fn ffmpeg_program() -> std::ffi::OsString {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let name = if cfg!(windows) {
                "ffmpeg.exe"
            } else {
                "ffmpeg"
            };
            let candidate = dir.join(name);
            if candidate.is_file() {
                return candidate.into_os_string();
            }
        }
    }
    std::ffi::OsString::from("ffmpeg")
}

/// Generate a small test clip with a solid color and tone using FFmpeg.
pub fn generate_test_clip(
    path: &Path,
    seconds: f64,
    size: &str,
    rate: u32,
    color: &str,
    frequency: u32,
) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let status = std::process::Command::new(ffmpeg_program())
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            &format!("color=c={color}:s={size}:r={rate}:d={seconds}"),
            "-f",
            "lavfi",
            "-i",
            &format!("sine=frequency={frequency}:sample_rate=8000:duration={seconds}"),
            "-ac",
            "1",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-pix_fmt",
            "yuv420p",
            "-g",
            &(rate * 2).to_string(),
            "-c:a",
            "aac",
            "-b:a",
            "24k",
            "-aac_coder",
            "fast",
            "-shortest",
            "-f",
            "mpegts",
        ])
        .arg(path)
        .status()?;
    if !status.success() {
        return Err(std::io::Error::other(
            "ffmpeg failed to generate test media",
        ));
    }
    Ok(())
}

/// Generate cyclic six-second marker segments with distinct colors.
///
/// The cyclic fixture segments are video-only so repeated independent files
/// keep exact 6.000 s timestamps. Tests that need audio use a continuous
/// generated clip or a separate-audio fixture.
pub fn generate_cyclic_segments(
    dir: &Path,
    total_seconds: f64,
    rate: u32,
) -> std::io::Result<Vec<PathBuf>> {
    std::fs::create_dir_all(dir)?;
    let colors = [
        "red", "orange", "yellow", "green", "cyan", "blue", "magenta", "white",
    ];
    let mut out = Vec::new();
    for (i, color) in colors.iter().enumerate() {
        let path = dir.join(format!("cycle-{i}.ts"));
        let seconds = total_seconds / colors.len() as f64;
        let status = std::process::Command::new(ffmpeg_program())
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                &format!("color=c={color}:s=64x64:r={rate}:d={seconds}"),
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-pix_fmt",
                "yuv420p",
                "-g",
                &(rate * 2).to_string(),
                "-muxdelay",
                "0",
                "-muxpreload",
                "0",
                "-f",
                "mpegts",
            ])
            .arg(&path)
            .status()?;
        if !status.success() {
            return Err(std::io::Error::other(format!(
                "ffmpeg failed to generate cyclic segment {}",
                path.display()
            )));
        }
        out.push(path);
    }
    Ok(out)
}

/// Generate a video-only clip (no audio) for negative tests.
pub fn generate_video_only_clip(path: &Path, seconds: f64, color: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let status = std::process::Command::new(ffmpeg_program())
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            &format!("color=c={color}:s=64x64:r=5:d={seconds}"),
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-pix_fmt",
            "yuv420p",
            "-f",
            "mpegts",
        ])
        .arg(path)
        .status()?;
    if !status.success() {
        return Err(std::io::Error::other(
            "ffmpeg failed to generate video-only media",
        ));
    }
    Ok(())
}
