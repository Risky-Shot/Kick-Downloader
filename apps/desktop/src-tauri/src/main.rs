#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, State};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::sync::oneshot;

#[derive(Default)]
struct AppState {
    active: Arc<Mutex<HashSet<String>>>,
}

#[derive(Debug, Clone, Serialize)]
struct ApiError {
    #[serde(skip_serializing_if = "Option::is_none")]
    code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    kind: Option<String>,
    message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    recovery: Option<String>,
}

impl ApiError {
    fn new(code: &str, message: impl Into<String>, recovery: impl Into<String>) -> Self {
        Self {
            code: Some(code.to_string()),
            kind: None,
            message: message.into(),
            recovery: Some(recovery.into()),
        }
    }

    fn from_engine(value: &Value) -> Self {
        let obj = value.get("error").unwrap_or(value);
        let text = |key: &str| {
            obj.get(key)
                .and_then(Value::as_str)
                .map(str::to_string)
        };
        Self {
            code: text("code"),
            kind: text("kind"),
            message: text("message").unwrap_or_else(|| "Engine command failed.".to_string()),
            recovery: text("recovery"),
        }
    }
}

type ApiResult<T> = Result<T, ApiError>;

fn default_quality() -> String {
    "best".to_string()
}
fn default_output() -> String {
    "separate".to_string()
}
fn default_mode() -> String {
    "fast".to_string()
}
fn default_dest() -> String {
    "./exports".to_string()
}
fn default_encoder() -> String {
    "auto".to_string()
}
fn default_fixture_base() -> String {
    "http://127.0.0.1:8787".to_string()
}

#[derive(Deserialize, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct RangePayload {
    id: String,
    start: String,
    end: String,
}

#[derive(Deserialize, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct JobPayload {
    source: String,
    #[serde(default = "default_quality")]
    quality: String,
    #[serde(default)]
    full: bool,
    #[serde(default)]
    ranges: Vec<RangePayload>,
    #[serde(default = "default_output")]
    output: String,
    #[serde(default = "default_mode")]
    mode: String,
    #[serde(default = "default_dest")]
    dest: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default = "default_encoder")]
    encoder: String,
    #[serde(default)]
    fixture: bool,
    #[serde(default = "default_fixture_base")]
    fixture_base: String,
    #[serde(default)]
    allow_loopback: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct InspectPayload {
    source: String,
    #[serde(default = "default_quality")]
    quality: String,
    #[serde(default)]
    fixture: bool,
    #[serde(default = "default_fixture_base")]
    fixture_base: String,
    #[serde(default)]
    allow_loopback: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct JobRefPayload {
    dest: String,
    job_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListPayload {
    dest: String,
}

fn cli_path() -> PathBuf {
    if let Ok(path) = std::env::var("KICKDL_CLI") {
        if !path.trim().is_empty() {
            return PathBuf::from(path);
        }
    }
    let exe_name = if cfg!(windows) { "kickdl.exe" } else { "kickdl" };
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let candidate = dir.join(exe_name);
            if candidate.exists() {
                return candidate;
            }
        }
    }
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    for profile in ["release", "debug"] {
        let candidate = workspace.join("target").join(profile).join(exe_name);
        if candidate.exists() {
            return candidate;
        }
    }
    workspace.join("target").join("debug").join(exe_name)
}

fn global_args(fixture: bool, fixture_base: &str, allow_loopback: bool) -> Vec<String> {
    let mut args = Vec::new();
    if fixture {
        args.push("--fixture".to_string());
    }
    if !fixture_base.trim().is_empty() {
        args.push("--fixture-base".to_string());
        args.push(fixture_base.trim().to_string());
    }
    if allow_loopback {
        args.push("--allow-loopback".to_string());
    }
    args
}

fn build_inspect_args(payload: &InspectPayload) -> Vec<String> {
    let mut args = global_args(payload.fixture, &payload.fixture_base, payload.allow_loopback);
    args.extend([
        "inspect".to_string(),
        "--source".to_string(),
        payload.source.clone(),
        "--quality".to_string(),
        payload.quality.clone(),
        "--json".to_string(),
    ]);
    args
}

fn build_job_args(payload: &JobPayload, command: &str) -> Vec<String> {
    let mut args = global_args(payload.fixture, &payload.fixture_base, payload.allow_loopback);
    args.extend([command.to_string(), "--source".to_string(), payload.source.clone()]);
    args.extend(["--quality".to_string(), payload.quality.clone()]);
    if payload.full {
        args.push("--full".to_string());
    }
    if !payload.full {
        for range in &payload.ranges {
            args.push("--range".to_string());
            args.push(format!(
                "{}={}-{}",
                range.id.trim(),
                range.start.trim(),
                range.end.trim()
            ));
        }
    }
    args.extend(["--output".to_string(), payload.output.clone()]);
    args.extend(["--mode".to_string(), payload.mode.clone()]);
    args.extend(["--dest".to_string(), payload.dest.clone()]);
    if let Some(name) = &payload.name {
        if !name.trim().is_empty() {
            args.extend(["--name".to_string(), name.trim().to_string()]);
        }
    }
    if command == "download" || command == "resume" {
        args.extend(["--encoder".to_string(), payload.encoder.clone()]);
    }
    args.push("--json".to_string());
    args
}

fn hide_console(cmd: &mut tokio::process::Command) {
    #[cfg(windows)]
    {
        cmd.creation_flags(0x0800_0000);
    }
    #[cfg(not(windows))]
    {
        let _ = cmd;
    }
}

async fn run_cli(args: Vec<String>) -> ApiResult<Value> {
    let exe = cli_path();
    if !exe.exists() {
        return Err(ApiError::new(
            "engine_missing",
            format!("Engine binary not found at {}.", exe.display()),
            "Build the workspace CLI with `cargo build -p kickdl`, or set KICKDL_CLI to kickdl.exe.",
        ));
    }
    let mut cmd = tokio::process::Command::new(&exe);
    cmd.args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    hide_console(&mut cmd);
    let output = cmd.output().await.map_err(|e| {
        ApiError::new(
            "engine_spawn_failed",
            format!("Cannot start engine {}: {e}", exe.display()),
            "Check that KICKDL_CLI points to a runnable kickdl binary.",
        )
    })?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let parsed: Option<Value> = serde_json::from_str(stdout.trim()).ok();
    if output.status.success() {
        if let Some(value) = parsed {
            return Ok(value);
        }
        return Err(ApiError::new(
            "engine_bad_output",
            "Engine returned no JSON report.",
            "Check that the binary at KICKDL_CLI is kickdl.",
        ));
    }
    if let Some(value) = parsed {
        if value.get("ok") == Some(&Value::Bool(false)) {
            return Err(ApiError::from_engine(&value));
        }
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let last_line = stderr
        .lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("(no stderr output)");
    Err(ApiError::new(
        "engine_failed",
        format!("Engine exited with {}: {last_line}", output.status),
        "Read the error above, then correct the source or settings.",
    ))
}

fn sanitize_component(value: &str) -> String {
    value
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn job_dir(dest: &str, job_id: &str) -> PathBuf {
    Path::new(dest)
        .join(".kickdl")
        .join("jobs")
        .join(sanitize_component(job_id))
}

struct EmitThrottle {
    last: Option<Instant>,
    stage: String,
}

impl EmitThrottle {
    fn new() -> Self {
        Self {
            last: None,
            stage: String::new(),
        }
    }

    fn should_emit(&mut self, stage: &str) -> bool {
        let now = Instant::now();
        let due = self
            .last
            .map(|t| now.duration_since(t) >= Duration::from_millis(250))
            .unwrap_or(true);
        if stage != self.stage || due {
            self.stage = stage.to_string();
            self.last = Some(now);
            true
        } else {
            false
        }
    }
}

fn debug_log(enabled: bool, message: &str) {
    if !enabled {
        return;
    }
    use std::io::Write;
    let millis = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let path = std::env::temp_dir().join("kickdl-desktop-debug.log");
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(file, "{millis} {message}");
    }
}

type Starter = Arc<Mutex<Option<oneshot::Sender<ApiResult<String>>>>>;

fn send_started(slot: &Starter, result: ApiResult<String>) {
    let sender = slot.lock().ok().and_then(|mut guard| guard.take());
    if let Some(tx) = sender {
        let _ = tx.send(result);
    }
}

fn spawn_job(
    app: AppHandle,
    state: &AppState,
    payload: &JobPayload,
    command: &str,
    expected: Option<String>,
) -> Result<tokio::sync::oneshot::Receiver<ApiResult<String>>, ApiError>
{
    let exe = cli_path();
    if !exe.exists() {
        return Err(ApiError::new(
            "engine_missing",
            format!("Engine binary not found at {}.", exe.display()),
            "Build the workspace CLI with `cargo build -p kickdl`, or set KICKDL_CLI to kickdl.exe.",
        ));
    }
    let args = build_job_args(payload, command);
    let mut cmd = tokio::process::Command::new(&exe);
    cmd.args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    hide_console(&mut cmd);
    let mut child = cmd.spawn().map_err(|e| {
        ApiError::new(
            "engine_spawn_failed",
            format!("Cannot start engine {}: {e}", exe.display()),
            "Check that KICKDL_CLI points to a runnable kickdl binary.",
        )
    })?;
    let stdout = child.stdout.take().ok_or_else(|| {
        ApiError::new(
            "engine_spawn_failed",
            "Engine has no stdout pipe.",
            "Restart the app.",
        )
    })?;
    let stderr = child.stderr.take().ok_or_else(|| {
        ApiError::new(
            "engine_spawn_failed",
            "Engine has no stderr pipe.",
            "Restart the app.",
        )
    })?;

    let (tx, rx) = oneshot::channel();
    let starter: Starter = Arc::new(Mutex::new(Some(tx)));
    let active = state.active.clone();
    let app_events = app.clone();
    let debug = std::env::var("KICKDL_DESKTOP_DEBUG").is_ok();
    debug_log(debug, &format!("spawned pid {:?} args {:?}", child.id(), args));

    let learned_id: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let learned_err = learned_id.clone();

    tokio::spawn(async move {
        let starter_err = starter.clone();
        let active_err = active.clone();
        let app_progress = app_events.clone();
        let err_task = async move {
            let mut lines = BufReader::new(stderr).lines();
            let mut throttle = EmitThrottle::new();
            let mut started = false;
            while let Ok(Some(line)) = lines.next_line().await {
                let trimmed = line.trim();
                if !trimmed.starts_with('{') {
                    debug_log(debug, &format!("stderr text: {trimmed}"));
                    continue;
                }
                let Ok(value) = serde_json::from_str::<Value>(trimmed) else {
                    debug_log(debug, &format!("stderr unparsed: {trimmed}"));
                    continue;
                };
                let Some(job_id) = value.get("job_id").and_then(Value::as_str) else {
                    continue;
                };
                let Some(stage) = value.get("stage").and_then(Value::as_str) else {
                    continue;
                };
                debug_log(
                    debug,
                    &format!(
                        "stderr event stage={stage} verified={}",
                        value
                            .get("verified_resources")
                            .and_then(Value::as_u64)
                            .unwrap_or(0)
                    ),
                );
                if !started {
                    started = true;
                    if let Ok(mut guard) = active_err.lock() {
                        guard.insert(job_id.to_string());
                    }
                    if let Ok(mut guard) = learned_err.lock() {
                        *guard = Some(job_id.to_string());
                    }
                    send_started(&starter_err, Ok(job_id.to_string()));
                    debug_log(debug, &format!("started sent job_id={job_id}"));
                }
                if throttle.should_emit(stage) {
                    let _ = app_progress.emit("job-progress", &value);
                    debug_log(debug, &format!("emitted progress stage={stage}"));
                }
            }
        };

        let out_task = async move {
            let mut buf = String::new();
            let mut reader = stdout;
            let _ = reader.read_to_string(&mut buf).await;
            buf
        };

        let ((), out_buf) = tokio::join!(err_task, out_task);
        debug_log(debug, "stderr closed and stdout read");
        let status = child.wait().await;
        debug_log(debug, &format!("child exited {:?}", status));
        let parsed: Option<Value> = serde_json::from_str(out_buf.trim()).ok();
        let reported_id = parsed
            .as_ref()
            .and_then(|v| v.get("job_id"))
            .and_then(Value::as_str)
            .map(str::to_string);

        let learned = learned_id.lock().ok().and_then(|guard| guard.clone());
        let job_id = match reported_id.or(learned) {
            Some(id) => {
                if let Ok(mut guard) = active.lock() {
                    guard.insert(id.clone());
                }
                send_started(&starter, Ok(id.clone()));
                Some(id)
            }
            None => {
                let fallback = expected.clone();
                if let Some(id) = &fallback {
                    send_started(&starter, Ok(id.clone()));
                } else {
                    let err = parsed
                        .as_ref()
                        .filter(|v| v.get("ok") == Some(&Value::Bool(false)))
                        .map(ApiError::from_engine)
                        .unwrap_or_else(|| {
                            ApiError::new(
                                "engine_failed",
                                format!(
                                    "Engine exited with {} before reporting a job ID.",
                                    status
                                        .as_ref()
                                        .map(|s| s.to_string())
                                        .unwrap_or_else(|_| "an unknown status".to_string())
                                ),
                                "Read the error in the Source tab and correct the request.",
                            )
                        });
                    send_started(&starter, Err(err));
                }
                fallback
            }
        };

        let ok = status.as_ref().map(|s| s.success()).unwrap_or(false)
            && parsed
                .as_ref()
                .and_then(|v| v.get("ok"))
                .and_then(Value::as_bool)
                == Some(true);
        if let Some(id) = &job_id {
            if let Ok(mut guard) = active.lock() {
                guard.remove(id);
            }
            let event = if ok {
                json!({"jobId": id, "ok": true, "report": parsed})
            } else {
                let error = parsed
                    .as_ref()
                    .filter(|v| v.get("ok") == Some(&Value::Bool(false)))
                    .map(ApiError::from_engine)
                    .unwrap_or_else(|| {
                        ApiError::new(
                            "engine_failed",
                            format!(
                                "Engine exited with {} without a final report.",
                                status
                                    .as_ref()
                                    .map(|s| s.to_string())
                                    .unwrap_or_else(|_| "an unknown status".to_string())
                            ),
                            "Use Retry to reuse verified cached media.",
                        )
                    });
                json!({"jobId": id, "ok": false, "error": error})
            };
            debug_log(debug, &format!("emitted job-finished job_id={id} ok={ok}"));
            let _ = app_events.emit("job-finished", event);
        } else {
            debug_log(debug, "no job id to report job-finished");
        }
    });

    Ok(rx)
}

#[tauri::command]
async fn inspect(payload: InspectPayload) -> ApiResult<Value> {
    run_cli(build_inspect_args(&payload)).await
}

#[tauri::command]
async fn plan(payload: JobPayload) -> ApiResult<Value> {
    run_cli(build_job_args(&payload, "plan")).await
}

#[tauri::command]
async fn enqueue(
    app: AppHandle,
    state: State<'_, AppState>,
    payload: JobPayload,
) -> ApiResult<Value> {
    let rx = spawn_job(app, &state, &payload, "download", None)?;
    let job_id = rx
        .await
        .map_err(|_| {
            ApiError::new(
                "engine_start_lost",
                "Engine task ended before reporting a job.",
                "Retry the download.",
            )
        })??;
    Ok(json!({"ok": true, "jobId": job_id}))
}

async fn resume_inner(
    app: AppHandle,
    state: State<'_, AppState>,
    payload: JobPayload,
    job_id: String,
) -> ApiResult<Value> {
    let marker = job_dir(&payload.dest, &job_id).join(".pause");
    if marker.exists() {
        let _ = std::fs::remove_file(&marker);
    }
    let running = state
        .active
        .lock()
        .map(|guard| guard.contains(&job_id))
        .unwrap_or(false);
    if running {
        return Ok(json!({"ok": true, "jobId": job_id}));
    }
    let rx = spawn_job(app, &state, &payload, "resume", Some(job_id))?;
    let actual = rx
        .await
        .map_err(|_| {
            ApiError::new(
                "engine_start_lost",
                "Engine task ended before reporting a job.",
                "Retry the download.",
            )
        })??;
    Ok(json!({"ok": true, "jobId": actual}))
}

#[tauri::command]
async fn resume(
    app: AppHandle,
    state: State<'_, AppState>,
    payload: JobPayload,
    job_id: String,
) -> ApiResult<Value> {
    resume_inner(app, state, payload, job_id).await
}

#[tauri::command]
async fn retry(
    app: AppHandle,
    state: State<'_, AppState>,
    payload: JobPayload,
    job_id: String,
) -> ApiResult<Value> {
    resume_inner(app, state, payload, job_id).await
}

#[tauri::command]
async fn pause(payload: JobRefPayload) -> ApiResult<Value> {
    let dir = job_dir(&payload.dest, &payload.job_id);
    if !dir.exists() {
        return Err(ApiError::new(
            "job_not_found",
            format!("Job folder does not exist for job {}.", payload.job_id),
            "Refresh the queue and try again.",
        ));
    }
    let marker = dir.join(".pause");
    std::fs::write(&marker, b"pause").map_err(|e| {
        ApiError::new(
            "pause_failed",
            format!("Cannot write pause marker: {e}"),
            "Check folder permissions for the destination.",
        )
    })?;
    Ok(json!({"ok": true, "jobId": payload.job_id, "paused": true}))
}

#[tauri::command]
async fn cancel(payload: JobRefPayload) -> ApiResult<Value> {
    run_cli(vec![
        "cancel".to_string(),
        "--dest".to_string(),
        payload.dest,
        "--job-id".to_string(),
        payload.job_id,
    ])
    .await
}

#[tauri::command]
async fn list_jobs(payload: ListPayload) -> ApiResult<Value> {
    let dest = payload.dest.clone();
    let mut value = run_cli(vec!["list".to_string(), "--dest".to_string(), dest.clone()]).await?;
    if let Some(jobs) = value.get_mut("jobs").and_then(|v| v.as_array_mut()) {
        for job in jobs {
            if let Some(job_id) = job.get("job_id").and_then(|v| v.as_str()) {
                let paused = job_dir(&dest, job_id).join(".pause").exists();
                if let Some(obj) = job.as_object_mut() {
                    obj.insert("paused".to_string(), json!(paused));
                }
            }
        }
    }
    Ok(value)
}

#[tauri::command]
async fn cli_info() -> ApiResult<Value> {
    let path = cli_path();
    Ok(json!({"path": path.display().to_string(), "exists": path.exists()}))
}

#[tauri::command]
async fn open_output_folder(path: String) -> ApiResult<Value> {
    let file = PathBuf::from(&path);
    let parent = file
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| {
            ApiError::new(
                "open_folder_failed",
                "Cannot find the folder for this output file.",
                "Open the destination folder manually.",
            )
        })?;
    let folder = std::path::absolute(parent).map_err(|e| {
        ApiError::new(
            "open_folder_failed",
            format!("Cannot resolve output folder {}: {e}", parent.display()),
            "The folder may have been moved or deleted.",
        )
    })?;
    if !folder.is_dir() {
        return Err(ApiError::new(
            "open_folder_failed",
            format!("Output path is not a folder: {}", folder.display()),
            "Open the destination folder manually.",
        ));
    }
    let mut cmd = if cfg!(target_os = "windows") {
        let mut c = std::process::Command::new("explorer.exe");
        c.arg(&folder);
        c
    } else if cfg!(target_os = "macos") {
        let mut c = std::process::Command::new("open");
        c.arg(&folder);
        c
    } else {
        let mut c = std::process::Command::new("xdg-open");
        c.arg(&folder);
        c
    };
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    cmd.spawn().map_err(|e| {
        ApiError::new(
            "open_folder_failed",
            format!("Cannot open folder: {e}"),
            "Open the destination folder manually.",
        )
    })?;
    Ok(json!({"ok": true, "folder": folder.display().to_string()}))
}

fn main() {
    tauri::Builder::default()
        .manage(AppState::default())
        .invoke_handler(tauri::generate_handler![
            inspect,
            plan,
            enqueue,
            resume,
            retry,
            pause,
            cancel,
            list_jobs,
            cli_info,
            open_output_folder
        ])
        .run(tauri::generate_context!())
        .expect("error while running kickdl desktop");
}
