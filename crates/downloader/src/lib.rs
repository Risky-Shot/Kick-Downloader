//! Bounded Tokio download scheduler, reqwest streaming, retry, cancellation
//! and resume support. Dispatches only resources from a complete plan.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures_util::stream::{self, StreamExt};
use kickdl_core::{format_time_us, redact_url, AppError, ErrorKind, ProgressEvent, Result};
use kickdl_hls::{Plan, PlannedResource};
use kickdl_providers::validate_remote_url;
use kickdl_storage::{ResourceRecord, Storage};
use reqwest::header::{CONTENT_RANGE, RANGE, RETRY_AFTER};
use reqwest::StatusCode;
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;
use tokio_util::sync::CancellationToken;
use url::Url;

pub type RenewalCallback = Arc<dyn Fn() -> Result<()> + Send + Sync>;
pub type ProgressCallback = Arc<dyn Fn(ProgressEvent) + Send + Sync>;

const MAX_PLAYLIST_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct DownloadConfig {
    pub global_concurrency: usize,
    pub job_concurrency: usize,
    pub per_origin_concurrency: usize,
    pub max_retries: u32,
    pub allow_loopback_http: bool,
    pub base_backoff_ms: u64,
    pub max_backoff_ms: u64,
    pub retry_after_cap_secs: u64,
    pub reserve_bytes: u64,
}

impl Default for DownloadConfig {
    fn default() -> Self {
        Self {
            global_concurrency: 12,
            job_concurrency: 6,
            per_origin_concurrency: 6,
            max_retries: 4,
            allow_loopback_http: false,
            base_backoff_ms: 100,
            max_backoff_ms: 5_000,
            retry_after_cap_secs: 60,
            reserve_bytes: 64 * 1024 * 1024,
        }
    }
}

#[derive(Clone)]
pub struct HttpClient {
    client: reqwest::Client,
    allow_loopback_http: bool,
    max_playlist_bytes: usize,
}

impl HttpClient {
    pub fn new(allow_loopback_http: bool) -> Result<Self> {
        let redirect_policy = reqwest::redirect::Policy::custom(move |attempt| {
            if attempt.previous().len() >= 5 {
                return attempt.error("too many redirects");
            }
            match validate_remote_url(attempt.url().as_str(), allow_loopback_http) {
                Ok(_) => attempt.follow(),
                Err(e) => attempt.error(e.message),
            }
        });
        let mut builder = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(15))
            .read_timeout(Duration::from_secs(60))
            .redirect(redirect_policy)
            .user_agent("kickdl/0.1");
        // Match the provider client: Windows native TLS on Windows, Rustls
        // elsewhere. Do not depend on which backend reqwest picks by default.
        #[cfg(windows)]
        {
            builder = builder.use_native_tls();
        }
        #[cfg(not(windows))]
        {
            builder = builder.use_rustls_tls();
        }
        let client = builder
            .build()
            .map_err(|e| AppError::network(format!("cannot build HTTP client: {e}")))?;
        Ok(Self {
            client,
            allow_loopback_http,
            max_playlist_bytes: MAX_PLAYLIST_BYTES,
        })
    }

    pub fn reqwest(&self) -> &reqwest::Client {
        &self.client
    }

    pub fn validate_url(&self, url: &str) -> Result<Url> {
        validate_remote_url(url, self.allow_loopback_http)
    }

    /// Fetch a small resource such as a playlist. Uses GET only.
    pub async fn get_bytes(&self, url: &str) -> Result<(Vec<u8>, String)> {
        self.validate_url(url)?;
        let response = self
            .client
            .get(url)
            .send()
            .await
            .map_err(|e| network_error(&e, "playlist"))?;
        let status = response.status();
        let final_url = response.url().to_string();
        self.validate_url(&final_url)?;
        if !status.is_success() {
            return Err(http_error(status, "playlist"));
        }
        if let Some(len) = response.content_length() {
            if len as usize > self.max_playlist_bytes {
                return Err(AppError::invalid_request(
                    "playlist is larger than the allowed limit",
                ));
            }
        }
        let mut body = Vec::new();
        let mut stream = response.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|e| network_error(&e, "playlist body"))?;
            if body.len() + chunk.len() > self.max_playlist_bytes {
                return Err(AppError::invalid_request(
                    "playlist is larger than the allowed limit",
                ));
            }
            body.extend_from_slice(&chunk);
        }
        Ok((body, final_url))
    }

    /// Fetch a playlist with bounded retries for transient errors.
    pub async fn fetch_playlist(
        &self,
        url: &str,
        cancel: &CancellationToken,
    ) -> Result<(Vec<u8>, String)> {
        self.fetch_with_retry(url, cancel, 4).await
    }

    async fn fetch_with_retry(
        &self,
        url: &str,
        cancel: &CancellationToken,
        max_retries: u32,
    ) -> Result<(Vec<u8>, String)> {
        let mut attempt = 0u32;
        loop {
            if cancel.is_cancelled() {
                return Err(AppError::cancelled());
            }
            match self.get_bytes(url).await {
                Ok(value) => return Ok(value),
                Err(err) => {
                    if !err.retryable || attempt >= max_retries {
                        return Err(err);
                    }
                    let delay = backoff_delay(attempt, 100, 5_000, 0);
                    tokio::select! {
                        _ = cancel.cancelled() => return Err(AppError::cancelled()),
                        _ = tokio::time::sleep(delay) => {}
                    }
                    attempt += 1;
                }
            }
        }
    }
}

pub struct DownloadContext {
    pub http: HttpClient,
    pub config: DownloadConfig,
    pub global_semaphore: Arc<tokio::sync::Semaphore>,
    origin_semaphores: Mutex<HashMap<String, Arc<tokio::sync::Semaphore>>>,
    pub cancel: CancellationToken,
    pub renewal: Option<RenewalCallback>,
}

impl DownloadContext {
    pub fn new(config: DownloadConfig) -> Result<Self> {
        let config = config.clone();
        let http = HttpClient::new(config.allow_loopback_http)?;
        Ok(Self {
            http,
            global_semaphore: Arc::new(tokio::sync::Semaphore::new(config.global_concurrency)),
            origin_semaphores: Mutex::new(HashMap::new()),
            cancel: CancellationToken::new(),
            renewal: None,
            config,
        })
    }

    fn origin_semaphore(&self, url: &str) -> Arc<tokio::sync::Semaphore> {
        let key = Url::parse(url)
            .ok()
            .and_then(|u| {
                let host = u.host_str()?.to_string();
                let port = u.port_or_known_default().unwrap_or(0);
                Some(format!("{}://{}:{}", u.scheme(), host, port))
            })
            .unwrap_or_else(|| "unknown".to_string());
        let mut map = self
            .origin_semaphores
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        map.entry(key)
            .or_insert_with(|| {
                Arc::new(tokio::sync::Semaphore::new(
                    self.config.per_origin_concurrency,
                ))
            })
            .clone()
    }
}

fn network_error(err: &reqwest::Error, context: &str) -> AppError {
    let detail = if err.is_timeout() {
        "request timed out".to_string()
    } else if err.is_connect() {
        "could not connect".to_string()
    } else {
        "request failed".to_string()
    };
    AppError::network(format!("{detail} while fetching {context}"))
}

fn http_error(status: StatusCode, context: &str) -> AppError {
    let code = status.as_u16();
    if code == 401 || code == 403 {
        AppError::needs_input(
            format!("HTTP status {code} while fetching {context}"),
            "Authorization was rejected. Refresh access or import the source again, then resume.",
        )
    } else {
        AppError::http_status(code, context)
    }
}

fn backoff_delay(attempt: u32, base_ms: u64, max_ms: u64, seed: u64) -> Duration {
    let exp = base_ms.saturating_mul(1u64 << attempt.min(16));
    let capped = exp.min(max_ms);
    // Deterministic small jitter (0..=25% of capped delay).
    let jitter = (seed
        .wrapping_mul(6364136223846793005)
        .wrapping_add(1442695040888963407)
        >> 33)
        % (capped / 4 + 1);
    Duration::from_millis(
        capped
            .saturating_add(jitter)
            .min(max_ms.saturating_add(max_ms / 4)),
    )
}

fn retry_after_secs(response: &reqwest::Response, cap: u64) -> Option<u64> {
    let header = response.headers().get(RETRY_AFTER)?;
    let text = header.to_str().ok()?.trim();
    let secs = text.parse::<u64>().ok()?;
    Some(secs.min(cap))
}

#[derive(Debug, Clone)]
pub struct JobPaths {
    pub destination: PathBuf,
    pub kickdl_dir: PathBuf,
    pub service_dir: PathBuf,
    pub job_dir: PathBuf,
    pub resources_dir: PathBuf,
    pub manifests_dir: PathBuf,
    pub tmp_dir: PathBuf,
}

impl JobPaths {
    pub fn new(destination: impl Into<PathBuf>, job_id: &str) -> Result<Self> {
        let destination = destination.into();
        let kickdl_dir = destination.join(".kickdl");
        let job_dir = kickdl_dir.join("jobs").join(sanitize_component(job_id));
        let resources_dir = job_dir.join("resources");
        let manifests_dir = job_dir.join("manifests");
        let tmp_dir = job_dir.join("tmp");
        Ok(Self {
            destination,
            service_dir: kickdl_dir.clone(),
            kickdl_dir,
            job_dir,
            resources_dir,
            manifests_dir,
            tmp_dir,
        })
    }

    pub fn ensure(&self) -> Result<()> {
        for dir in [
            &self.destination,
            &self.resources_dir,
            &self.manifests_dir,
            &self.tmp_dir,
        ] {
            std::fs::create_dir_all(dir).map_err(|e| {
                AppError::filesystem(format!("cannot create folder {}: {e}", dir.display()))
            })?;
        }
        Ok(())
    }

    pub fn cancel_marker(&self) -> PathBuf {
        self.job_dir.join(".cancel")
    }
}

pub fn sanitize_component(input: &str) -> String {
    let mut out = String::new();
    for ch in input.chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' || ch == '.' {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    let trimmed = out.trim_matches('.').to_string();
    if trimmed.is_empty() {
        "item".to_string()
    } else {
        trimmed
    }
}

fn resource_extension(uri: &str) -> String {
    let path = Url::parse(uri)
        .map(|u| u.path().to_string())
        .unwrap_or_else(|_| uri.to_string());
    let ext = Path::new(&path)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if !ext.is_empty() && ext.len() <= 5 && ext.bytes().all(|b| b.is_ascii_alphanumeric()) {
        ext
    } else {
        "bin".to_string()
    }
}

pub async fn sha256_file(path: &Path) -> Result<(u64, String)> {
    use tokio::io::AsyncReadExt;
    let mut file = tokio::fs::File::open(path)
        .await
        .map_err(|e| AppError::filesystem(format!("cannot read cached file: {e}")))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 128 * 1024];
    let mut size = 0u64;
    loop {
        let read = file
            .read(&mut buf)
            .await
            .map_err(|e| AppError::filesystem(format!("cannot read cached file: {e}")))?;
        if read == 0 {
            break;
        }
        hasher.update(&buf[..read]);
        size += read as u64;
    }
    Ok((size, hex::encode(hasher.finalize())))
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct DownloadedResource {
    pub resource_key: String,
    pub uri_identity: String,
    pub relative_path: String,
    pub size: u64,
    pub sha256: String,
    pub track: String,
    pub epoch: u64,
    pub sequence: u64,
    pub init: bool,
    pub reused: bool,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct DownloadReport {
    pub job_id: String,
    pub job_dir: String,
    pub resources: Vec<DownloadedResource>,
    pub total_resources: usize,
    pub downloaded_count: usize,
    pub reused_count: usize,
    pub bytes_downloaded: u64,
    pub bytes_total: u64,
    pub resources_verified_remaining: usize,
}

struct ProgressTracker {
    job_id: String,
    revision: AtomicU64,
    total: usize,
    verified: AtomicU64,
    bytes_downloaded: AtomicU64,
    bytes_total: u64,
    start: Instant,
    last_emit: Mutex<Option<Instant>>,
    callback: Option<ProgressCallback>,
    stage: Mutex<String>,
}

impl ProgressTracker {
    fn emit(&self, force: bool, message: Option<String>) {
        let callback = match &self.callback {
            Some(cb) => cb.clone(),
            None => return,
        };
        let now = Instant::now();
        {
            let mut last = self.last_emit.lock().unwrap_or_else(|p| p.into_inner());
            if !force {
                if let Some(prev) = *last {
                    if now.duration_since(prev) < Duration::from_millis(250) {
                        return;
                    }
                }
            }
            *last = Some(now);
        }
        let verified = self.verified.load(Ordering::SeqCst) as usize;
        let bytes = self.bytes_downloaded.load(Ordering::SeqCst);
        let elapsed = now.duration_since(self.start).as_secs_f64().max(0.001);
        let speed = (bytes as f64 / elapsed) as u64;
        let remaining = self.bytes_total.saturating_sub(bytes);
        let eta = remaining.checked_div(speed);
        let event = ProgressEvent {
            job_id: self.job_id.clone(),
            revision: self.revision.fetch_add(1, Ordering::SeqCst) + 1,
            stage: self.stage.lock().unwrap_or_else(|p| p.into_inner()).clone(),
            verified_resources: verified,
            total_resources: self.total,
            bytes_downloaded: bytes,
            bytes_total: if self.bytes_total > 0 {
                Some(self.bytes_total)
            } else {
                None
            },
            speed_bps: Some(speed),
            eta_secs: eta,
            message,
        };
        callback(event);
    }

    fn set_stage(&self, stage: &str, message: Option<String>) {
        *self.stage.lock().unwrap_or_else(|p| p.into_inner()) = stage.to_string();
        self.emit(true, message);
    }
}

/// Persist job, ranges and range-resource mappings. Source URLs stored here
/// are redacted identities only.
pub async fn persist_plan(storage: &Storage, job_id: &str, plan: &Plan) -> Result<()> {
    for (ordinal, range) in plan.ranges.iter().enumerate() {
        storage
            .upsert_range(kickdl_storage::RangeRecord {
                job_id: job_id.to_string(),
                ordinal,
                range_id: range.range.id.clone(),
                start_us: range.range.start_us,
                end_us: range.range.end_us,
            })
            .await?;
        let mut map_ordinal = 0usize;
        let mut entries: Vec<(usize, String)> = Vec::new();
        for range_track in &range.tracks {
            for segment in &range_track.segments {
                if let Some(init_key) = &segment.init_key {
                    entries.push((map_ordinal, init_key.cache_key()));
                    map_ordinal += 1;
                }
                entries.push((map_ordinal, segment.key.cache_key()));
                map_ordinal += 1;
            }
        }
        if !entries.is_empty() {
            storage
                .map_range_resources(job_id, &range.range.id, entries)
                .await?;
        }
    }
    Ok(())
}

fn disk_space_check(root: &Path, estimated_bytes: Option<u64>, reserve_bytes: u64) -> Result<()> {
    let needed = match estimated_bytes {
        Some(est) => est.saturating_add(reserve_bytes),
        None => reserve_bytes,
    };
    let available = fs2::available_space(root).unwrap_or(u64::MAX);
    if available < needed {
        return Err(AppError::storage(format!(
            "low disk space: {} bytes available, {} bytes needed",
            available, needed
        )));
    }
    Ok(())
}

async fn acquire_permit(
    semaphore: &Arc<tokio::sync::Semaphore>,
    cancel: &CancellationToken,
) -> Result<tokio::sync::OwnedSemaphorePermit> {
    let semaphore = semaphore.clone();
    tokio::select! {
        permit = semaphore.acquire_owned() => {
            permit.map_err(|_| AppError::internal("semaphore closed"))
        }
        _ = cancel.cancelled() => Err(AppError::cancelled()),
    }
}

static PART_COUNTER: AtomicU64 = AtomicU64::new(0);

fn part_path_for(target: &Path) -> PathBuf {
    let n = PART_COUNTER.fetch_add(1, Ordering::SeqCst);
    let pid = std::process::id();
    let name = target
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "resource.bin".to_string());
    target.with_file_name(format!(".{name}.{pid}.{n}.part"))
}

async fn stream_to_part(
    response: reqwest::Response,
    part_path: &Path,
    expected_length: Option<u64>,
    cancel: &CancellationToken,
) -> Result<(u64, String)> {
    let mut file = tokio::fs::File::create(part_path)
        .await
        .map_err(|e| io_write_error(&e))?;
    let mut hasher = Sha256::new();
    let mut total = 0u64;
    let mut body = response.bytes_stream();
    loop {
        let next = tokio::select! {
            _ = cancel.cancelled() => {
                drop(file);
                let _ = tokio::fs::remove_file(part_path).await;
                return Err(AppError::cancelled());
            }
            chunk = body.next() => chunk,
        };
        let Some(chunk) = next else { break };
        let chunk = match chunk {
            Ok(c) => c,
            Err(e) => {
                drop(file);
                let _ = tokio::fs::remove_file(part_path).await;
                return Err(network_error(&e, "media resource"));
            }
        };
        total = total
            .checked_add(chunk.len() as u64)
            .ok_or_else(|| AppError::storage("resource size overflow"))?;
        if let Some(expected) = expected_length {
            if total > expected {
                drop(file);
                let _ = tokio::fs::remove_file(part_path).await;
                return Err(AppError::byte_range(
                    "server sent more bytes than the requested byte range",
                ));
            }
        }
        if let Err(e) = file.write_all(&chunk).await {
            drop(file);
            let _ = tokio::fs::remove_file(part_path).await;
            return Err(io_write_error(&e));
        }
        hasher.update(&chunk);
    }
    if let Err(e) = file.flush().await {
        drop(file);
        let _ = tokio::fs::remove_file(part_path).await;
        return Err(io_write_error(&e));
    }
    if let Err(e) = file.sync_all().await {
        drop(file);
        let _ = tokio::fs::remove_file(part_path).await;
        return Err(io_write_error(&e));
    }
    drop(file);
    if let Some(expected) = expected_length {
        if total != expected {
            let _ = tokio::fs::remove_file(part_path).await;
            return Err(AppError::byte_range(format!(
                "response length {total} does not match expected {expected}"
            )));
        }
    }
    Ok((total, hex::encode(hasher.finalize())))
}

fn io_write_error(err: &std::io::Error) -> AppError {
    let raw = err.raw_os_error().unwrap_or(0);
    if err.kind() == std::io::ErrorKind::StorageFull || raw == 28 || raw == 112 {
        AppError::storage(
            "disk is full; completed resources are kept and partial transfers were removed",
        )
    } else {
        AppError::filesystem(format!("write failed: {err}"))
    }
}

fn parse_content_range(value: &str) -> Option<(u64, u64)> {
    let rest = value.trim().strip_prefix("bytes ")?;
    let (range_part, _total) = rest.split_once('/')?;
    let (start, end) = range_part.split_once('-')?;
    Some((start.parse().ok()?, end.parse().ok()?))
}

async fn fetch_resource_once(
    ctx: &DownloadContext,
    resource: &PlannedResource,
    part_path: &Path,
    renewal: &mut bool,
) -> Result<(u64, String)> {
    ctx.http.validate_url(&resource.uri)?;
    let mut request = ctx.http.reqwest().get(&resource.uri);
    if let Some(range) = &resource.byte_range {
        let end = range
            .offset
            .checked_add(range.length)
            .and_then(|v| v.checked_sub(1))
            .ok_or_else(|| AppError::byte_range("invalid byte range"))?;
        request = request.header(RANGE, format!("bytes={}-{}", range.offset, end));
    }
    let response = request
        .send()
        .await
        .map_err(|e| network_error(&e, "media resource"))?;
    let status = response.status();
    if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
        if !*renewal {
            *renewal = true;
            if let Some(callback) = &ctx.renewal {
                callback()?;
                return Err(AppError::network(
                    "authorization renewed; retrying resource",
                ));
            }
        }
        return Err(http_error(status, "media resource"));
    }
    if status == StatusCode::TOO_MANY_REQUESTS {
        let secs = retry_after_secs(&response, ctx.config.retry_after_cap_secs).unwrap_or(1);
        let err = AppError::http_status(429, "media resource");
        tokio::time::sleep(Duration::from_secs(secs)).await;
        return Err(err);
    }
    if !status.is_success() {
        return Err(http_error(status, "media resource"));
    }
    match &resource.byte_range {
        Some(range) => {
            if status != StatusCode::PARTIAL_CONTENT {
                // Abort before consuming the full object.
                drop(response);
                return Err(AppError::byte_range(
                    "server ignored the Range request (expected HTTP 206)",
                ));
            }
            let content_range = response
                .headers()
                .get(CONTENT_RANGE)
                .and_then(|v| v.to_str().ok())
                .map(str::to_string);
            let expected_end = range
                .offset
                .checked_add(range.length)
                .and_then(|v| v.checked_sub(1))
                .ok_or_else(|| AppError::byte_range("invalid byte range"))?;
            match content_range.as_deref().and_then(parse_content_range) {
                Some((start, end)) if start == range.offset && end == expected_end => {}
                _ => {
                    drop(response);
                    return Err(AppError::byte_range(
                        "Content-Range does not match the requested byte range",
                    ));
                }
            }
            if let Some(len) = response.content_length() {
                if len != range.length {
                    drop(response);
                    return Err(AppError::byte_range(
                        "Content-Length does not match the requested byte range length",
                    ));
                }
            }
            stream_to_part(response, part_path, Some(range.length), &ctx.cancel).await
        }
        None => {
            if status == StatusCode::PARTIAL_CONTENT {
                drop(response);
                return Err(AppError::byte_range(
                    "unexpected 206 response for a request without a byte range",
                ));
            }
            let expected = response.content_length();
            stream_to_part(response, part_path, expected, &ctx.cancel).await
        }
    }
}

async fn fetch_resource_with_retry(
    ctx: &DownloadContext,
    resource: &PlannedResource,
    part_path: &Path,
) -> Result<(u64, String)> {
    let mut attempt = 0u32;
    let mut renewal_used = false;
    let seed = u64::from_le_bytes(
        resource.key.cache_key().as_bytes()[..8]
            .try_into()
            .unwrap_or([0; 8]),
    );
    loop {
        if ctx.cancel.is_cancelled() {
            return Err(AppError::cancelled());
        }
        let attempt_result = tokio::select! {
            _ = ctx.cancel.cancelled() => return Err(AppError::cancelled()),
            result = fetch_resource_once(ctx, resource, part_path, &mut renewal_used) => result,
        };
        match attempt_result {
            Ok(value) => return Ok(value),
            Err(err) => {
                if err.kind == ErrorKind::Cancelled {
                    return Err(err);
                }
                let retryable = match err.kind {
                    ErrorKind::Network => true,
                    ErrorKind::HttpStatus => err.retryable,
                    _ => false,
                };
                if !retryable || attempt >= ctx.config.max_retries {
                    return Err(err);
                }
                let delay = backoff_delay(
                    attempt,
                    ctx.config.base_backoff_ms,
                    ctx.config.max_backoff_ms,
                    seed.wrapping_add(u64::from(attempt)),
                );
                tokio::select! {
                    _ = ctx.cancel.cancelled() => return Err(AppError::cancelled()),
                    _ = tokio::time::sleep(delay) => {}
                }
                attempt += 1;
            }
        }
    }
}

/// Download only the planned resources, verify cached files by size and
/// checksum, and stream new resources to disk with bounded concurrency.
pub async fn download_plan(
    plan: &Plan,
    paths: &JobPaths,
    job_id: &str,
    storage: Option<&Storage>,
    ctx: &DownloadContext,
    progress: Option<ProgressCallback>,
) -> Result<DownloadReport> {
    paths.ensure()?;
    let _ = std::fs::remove_file(paths.cancel_marker());
    // Discard stale partial transfers from an earlier interrupted run. Only
    // files inside this owned job folder are touched.
    if let Ok(entries) = std::fs::read_dir(&paths.resources_dir) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with('.') && name.ends_with(".part") {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
    disk_space_check(
        &paths.destination,
        plan.estimated_bytes,
        ctx.config.reserve_bytes,
    )?;
    if let Some(db) = storage {
        if db.get_job(job_id).await?.is_none() {
            db.upsert_job(kickdl_storage::JobRecord {
                job_id: job_id.to_string(),
                source_identity: plan.source_identity.clone(),
                source_version: plan.source_version.clone(),
                quality: plan.quality.clone(),
                output: "separate".to_string(),
                mode: "accurate".to_string(),
                container: "mp4".to_string(),
                destination: paths.destination.display().to_string(),
                state: "downloading".to_string(),
                error_code: None,
                error_message: None,
            })
            .await?;
        }
    }

    // Existing verified records for resume.
    let existing: HashMap<String, ResourceRecord> = match storage {
        Some(db) => db
            .list_resources(job_id)
            .await?
            .into_iter()
            .map(|r| (r.resource_key.clone(), r))
            .collect(),
        None => HashMap::new(),
    };

    let mut reused_resources: Vec<DownloadedResource> = Vec::new();
    let mut to_fetch: Vec<PlannedResource> = Vec::new();
    let mut reused_count = 0usize;
    let mut reused_bytes = 0u64;
    for resource in &plan.resources {
        let cache_key = resource.key.cache_key();
        let rel = format!(
            "resources/{cache_key}.{}",
            resource_extension(&resource.uri)
        );
        let target = paths.job_dir.join(&rel);
        let mut reusable = false;
        if let Some(record) = existing.get(&cache_key) {
            if record.status == "verified" && target.exists() {
                if let Ok(meta) = tokio::fs::metadata(&target).await {
                    if meta.len() == record.size {
                        if let Ok((size, sha)) = sha256_file(&target).await {
                            if size == record.size && sha == record.sha256 {
                                reusable = true;
                                reused_count += 1;
                                reused_bytes = reused_bytes.saturating_add(size);
                                reused_resources.push(DownloadedResource {
                                    resource_key: cache_key.clone(),
                                    uri_identity: resource.key.uri_identity.clone(),
                                    relative_path: rel.clone(),
                                    size,
                                    sha256: sha,
                                    track: resource.key.track.as_str().to_string(),
                                    epoch: resource.epoch,
                                    sequence: resource.sequence,
                                    init: resource.init,
                                    reused: true,
                                });
                            }
                        }
                    }
                }
            }
        }
        if !reusable {
            to_fetch.push(resource.clone());
        }
    }

    let tracker = Arc::new(ProgressTracker {
        job_id: job_id.to_string(),
        revision: AtomicU64::new(0),
        total: plan.resources.len(),
        verified: AtomicU64::new(reused_count as u64),
        bytes_downloaded: AtomicU64::new(reused_bytes),
        bytes_total: plan.estimated_bytes.unwrap_or(0),
        start: Instant::now(),
        last_emit: Mutex::new(None),
        callback: progress,
        stage: Mutex::new("downloading".to_string()),
    });
    tracker.emit(
        true,
        Some(format!("{reused_count} cached resources verified")),
    );

    // Poll the cancel marker so another process can request cancellation.
    let marker = paths.cancel_marker();
    let cancel_for_marker = ctx.cancel.clone();
    let marker_task = tokio::spawn(async move {
        loop {
            if marker.exists() {
                cancel_for_marker.cancel();
                break;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    });

    let total_resources = plan.resources.len();
    let mut fetched: Vec<DownloadedResource> = Vec::new();
    let mut bytes_downloaded_new = 0u64;
    let mut first_error: Option<AppError> = None;

    {
        let tracker = tracker.clone();
        let ctx_ref = ctx;
        let existing_ref = &existing;
        let paths_ref = paths;
        let mut stream = stream::iter(to_fetch.into_iter().map(|resource| {
            let tracker = tracker.clone();
            async move {
                let cache_key = resource.key.cache_key();
                let rel = format!(
                    "resources/{cache_key}.{}",
                    resource_extension(&resource.uri)
                );
                let target = paths_ref.job_dir.join(&rel);
                // Cooperative pause: stop starting new requests while the
                // owned job folder contains a .pause marker.
                let pause_marker = paths_ref.job_dir.join(".pause");
                loop {
                    if ctx_ref.cancel.is_cancelled() {
                        return Err(AppError::cancelled());
                    }
                    if !pause_marker.exists() {
                        break;
                    }
                    tokio::select! {
                        _ = ctx_ref.cancel.cancelled() => return Err(AppError::cancelled()),
                        _ = tokio::time::sleep(Duration::from_millis(100)) => {}
                    }
                }
                let global = acquire_permit(&ctx_ref.global_semaphore, &ctx_ref.cancel).await?;
                let origin_sem = ctx_ref.origin_semaphore(&resource.uri);
                let _origin = acquire_permit(&origin_sem, &ctx_ref.cancel).await?;
                if ctx_ref.cancel.is_cancelled() {
                    drop(global);
                    return Err(AppError::cancelled());
                }
                let part = part_path_for(&target);
                let result = fetch_resource_with_retry(ctx_ref, &resource, &part).await;
                drop(_origin);
                drop(global);
                let (size, sha) = result?;
                if target.exists() {
                    // Replace a corrupt or stale cached file only after the new
                    // file passed length and checksum verification.
                    let _ = tokio::fs::remove_file(&target).await;
                }
                tokio::fs::rename(&part, &target).await.map_err(|e| {
                    AppError::filesystem(format!("cannot publish cached resource: {e}"))
                })?;
                if let Some(db) = storage {
                    db.upsert_resource(ResourceRecord {
                        job_id: job_id.to_string(),
                        resource_key: cache_key.clone(),
                        uri_identity: resource.key.uri_identity.clone(),
                        relative_path: rel.clone(),
                        size,
                        sha256: sha.clone(),
                        status: "verified".to_string(),
                        track: resource.key.track.as_str().to_string(),
                        epoch: resource.epoch,
                        sequence: resource.sequence,
                        byte_range: resource
                            .byte_range
                            .as_ref()
                            .map(|r| format!("{}@{}", r.length, r.offset)),
                    })
                    .await?;
                }
                let _ = existing_ref;
                tracker.verified.fetch_add(1, Ordering::SeqCst);
                tracker.bytes_downloaded.fetch_add(size, Ordering::SeqCst);
                let done = tracker.verified.load(Ordering::SeqCst) as usize;
                tracker.emit(done == total_resources, None);
                Ok::<DownloadedResource, AppError>(DownloadedResource {
                    resource_key: cache_key,
                    uri_identity: resource.key.uri_identity.clone(),
                    relative_path: rel,
                    size,
                    sha256: sha,
                    track: resource.key.track.as_str().to_string(),
                    epoch: resource.epoch,
                    sequence: resource.sequence,
                    init: resource.init,
                    reused: false,
                })
            }
        }))
        .buffer_unordered(ctx.config.job_concurrency.max(1));

        while let Some(result) = stream.next().await {
            match result {
                Ok(resource) => {
                    bytes_downloaded_new = bytes_downloaded_new.saturating_add(resource.size);
                    fetched.push(resource);
                }
                Err(err) => {
                    if err.kind != ErrorKind::Cancelled {
                        if first_error.is_none() {
                            first_error = Some(err);
                        }
                        // Stop dispatch and clean up in-flight partial writes.
                        ctx.cancel.cancel();
                    }
                }
            }
        }
    }
    marker_task.abort();

    if let Some(err) = first_error {
        return Err(err);
    }
    if ctx.cancel.is_cancelled() {
        return Err(AppError::cancelled());
    }

    let downloaded_count = fetched.len();
    let mut resources = reused_resources;
    resources.extend(fetched);
    // Keep plan order in the report for determinism.
    let order: HashMap<String, usize> = plan
        .resources
        .iter()
        .enumerate()
        .map(|(i, r)| (r.key.cache_key(), i))
        .collect();
    resources.sort_by_key(|r| order.get(&r.resource_key).copied().unwrap_or(usize::MAX));
    let bytes_total = resources.iter().map(|r| r.size).sum::<u64>();

    tracker.set_stage(
        "downloaded",
        Some("all planned resources verified".to_string()),
    );

    Ok(DownloadReport {
        job_id: job_id.to_string(),
        job_dir: paths.job_dir.display().to_string(),
        resources,
        total_resources,
        downloaded_count,
        reused_count,
        bytes_downloaded: bytes_downloaded_new,
        bytes_total,
        resources_verified_remaining: total_resources,
    })
}

/// Fetch a whole remote file (direct MP4 clip) on explicit download. Streams
/// to a temporary path and returns size and checksum. Partial downloads are
/// not supported for remote MP4.
pub async fn download_url_to_file(
    url: &str,
    target_path: &Path,
    ctx: &DownloadContext,
) -> Result<(u64, String)> {
    ctx.http.validate_url(url)?;
    let resource = PlannedResource {
        key: kickdl_hls::ResourceKey {
            track: kickdl_hls::TrackKind::Video,
            init: false,
            epoch: 0,
            sequence: 0,
            byte_range: None,
            uri_identity: redact_url(url),
        },
        uri: url.to_string(),
        init: false,
        epoch: 0,
        sequence: 0,
        byte_range: None,
        duration_us: 0,
        estimated_bytes: None,
    };
    if let Some(parent) = target_path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| AppError::filesystem(format!("cannot create folder: {e}")))?;
    }
    let part = part_path_for(target_path);
    let (size, sha) = fetch_resource_with_retry(ctx, &resource, &part).await?;
    if target_path.exists() {
        let _ = tokio::fs::remove_file(target_path).await;
    }
    tokio::fs::rename(&part, target_path)
        .await
        .map_err(|e| AppError::filesystem(format!("cannot publish download: {e}")))?;
    Ok((size, sha))
}

/// Compute a deterministic job id from the redacted source identity and job
/// shape. Expiring query tokens do not change the job id.
pub fn compute_job_id(
    source_identity: &str,
    quality: &str,
    full: bool,
    ranges: &[kickdl_core::TimeRange],
    output: &str,
    mode: &str,
    container: &str,
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(source_identity.as_bytes());
    hasher.update(quality.as_bytes());
    hasher.update([u8::from(full)]);
    for range in ranges {
        hasher.update(range.id.as_bytes());
        hasher.update(range.start_us.to_le_bytes());
        hasher.update(range.end_us.to_le_bytes());
    }
    hasher.update(output.as_bytes());
    hasher.update(mode.as_bytes());
    hasher.update(container.as_bytes());
    hex::encode(hasher.finalize())[..16].to_string()
}

/// Format a duration for reports.
pub fn format_duration(us: u64) -> String {
    format_time_us(us)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn job_id_ignores_query_tokens() {
        let a = compute_job_id(
            &redact_url("https://cdn.example/vod.m3u8?token=one"),
            "best",
            false,
            &[kickdl_core::TimeRange::new("A", 0, 10)],
            "separate",
            "accurate",
            "mp4",
        );
        let b = compute_job_id(
            &redact_url("https://cdn.example/vod.m3u8?token=two"),
            "best",
            false,
            &[kickdl_core::TimeRange::new("A", 0, 10)],
            "separate",
            "accurate",
            "mp4",
        );
        assert_eq!(a, b);
    }

    #[test]
    fn sanitizes_component() {
        assert_eq!(sanitize_component("../evil name"), "_evil_name");
        assert_eq!(sanitize_component("CON"), "CON");
    }
}
