//! SQLite persistence on a dedicated database worker thread.

use std::path::PathBuf;
use std::sync::mpsc as std_mpsc;
use std::thread;

use kickdl_core::{AppError, Result};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, oneshot};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobRecord {
    pub job_id: String,
    pub source_identity: String,
    pub source_version: String,
    pub quality: String,
    pub output: String,
    pub mode: String,
    pub container: String,
    pub destination: String,
    pub state: String,
    pub error_code: Option<String>,
    pub error_message: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RangeRecord {
    pub job_id: String,
    pub ordinal: usize,
    pub range_id: String,
    pub start_us: u64,
    pub end_us: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResourceRecord {
    pub job_id: String,
    pub resource_key: String,
    pub uri_identity: String,
    pub relative_path: String,
    pub size: u64,
    pub sha256: String,
    pub status: String,
    pub track: String,
    pub epoch: u64,
    pub sequence: u64,
    pub byte_range: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OutputRecord {
    pub job_id: String,
    pub output_id: String,
    pub range_id: Option<String>,
    pub path: String,
    pub duration_us: Option<u64>,
    pub sha256: Option<String>,
    pub state: String,
}

enum Command {
    UpsertJob {
        job: JobRecord,
        reply: oneshot::Sender<Result<()>>,
    },
    UpdateJobState {
        job_id: String,
        state: String,
        error_code: Option<String>,
        error_message: Option<String>,
        reply: oneshot::Sender<Result<()>>,
    },
    GetJob {
        job_id: String,
        reply: oneshot::Sender<Result<Option<JobRecord>>>,
    },
    ListJobs {
        reply: oneshot::Sender<Result<Vec<JobRecord>>>,
    },
    UpsertRange {
        range: RangeRecord,
        reply: oneshot::Sender<Result<()>>,
    },
    ListRanges {
        job_id: String,
        reply: oneshot::Sender<Result<Vec<RangeRecord>>>,
    },
    UpsertResource {
        resource: ResourceRecord,
        reply: oneshot::Sender<Result<()>>,
    },
    ListResources {
        job_id: String,
        reply: oneshot::Sender<Result<Vec<ResourceRecord>>>,
    },
    MapRangeResource {
        job_id: String,
        range_id: String,
        ordinal: usize,
        resource_key: String,
        reply: oneshot::Sender<Result<()>>,
    },
    MapRangeResources {
        job_id: String,
        range_id: String,
        entries: Vec<(usize, String)>,
        reply: oneshot::Sender<Result<()>>,
    },
    ListRangeResources {
        job_id: String,
        range_id: String,
        reply: oneshot::Sender<Result<Vec<String>>>,
    },
    UpsertOutput {
        output: OutputRecord,
        reply: oneshot::Sender<Result<()>>,
    },
    ListOutputs {
        job_id: String,
        reply: oneshot::Sender<Result<Vec<OutputRecord>>>,
    },
    SetSetting {
        key: String,
        value: String,
        reply: oneshot::Sender<Result<()>>,
    },
    GetSetting {
        key: String,
        reply: oneshot::Sender<Result<Option<String>>>,
    },
}

pub struct Storage {
    tx: mpsc::UnboundedSender<Command>,
    _join: Option<thread::JoinHandle<()>>,
}

impl Storage {
    pub fn open(path: impl Into<PathBuf>) -> Result<Self> {
        let path = path.into();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| AppError::storage(format!("cannot create database folder: {e}")))?;
        }
        let (ready_tx, ready_rx) = std_mpsc::channel::<Result<()>>();
        let (tx, rx) = mpsc::unbounded_channel::<Command>();
        let db_path = path.clone();
        let handle = thread::Builder::new()
            .name("kickdl-db".to_string())
            .spawn(move || {
                let conn = match Connection::open(&db_path) {
                    Ok(conn) => conn,
                    Err(e) => {
                        let _ = ready_tx
                            .send(Err(AppError::storage(format!("cannot open database: {e}"))));
                        return;
                    }
                };
                if let Err(e) = migrate(&conn) {
                    let _ = ready_tx.send(Err(e));
                    return;
                }
                let _ = ready_tx.send(Ok(()));
                worker_loop(conn, rx);
            })
            .map_err(|e| AppError::storage(format!("cannot start database worker: {e}")))?;
        match ready_rx.recv() {
            Ok(Ok(())) => Ok(Self {
                tx,
                _join: Some(handle),
            }),
            Ok(Err(e)) => Err(e),
            Err(_) => Err(AppError::storage("database worker stopped during startup")),
        }
    }

    async fn call<T>(
        &self,
        build: impl FnOnce(oneshot::Sender<Result<T>>) -> Command,
    ) -> Result<T> {
        let (reply_tx, reply_rx) = oneshot::channel();
        self.tx
            .send(build(reply_tx))
            .map_err(|_| AppError::storage("database worker is not running"))?;
        reply_rx
            .await
            .map_err(|_| AppError::storage("database worker dropped the request"))?
    }

    pub async fn upsert_job(&self, job: JobRecord) -> Result<()> {
        self.call(|reply| Command::UpsertJob { job, reply }).await
    }

    pub async fn update_job_state(
        &self,
        job_id: &str,
        state: &str,
        error_code: Option<&str>,
        error_message: Option<&str>,
    ) -> Result<()> {
        let job_id = job_id.to_string();
        let state = state.to_string();
        let error_code = error_code.map(str::to_string);
        let error_message = error_message.map(str::to_string);
        self.call(|reply| Command::UpdateJobState {
            job_id,
            state,
            error_code,
            error_message,
            reply,
        })
        .await
    }

    pub async fn get_job(&self, job_id: &str) -> Result<Option<JobRecord>> {
        let job_id = job_id.to_string();
        self.call(|reply| Command::GetJob { job_id, reply }).await
    }

    pub async fn list_jobs(&self) -> Result<Vec<JobRecord>> {
        self.call(|reply| Command::ListJobs { reply }).await
    }

    pub async fn upsert_range(&self, range: RangeRecord) -> Result<()> {
        self.call(|reply| Command::UpsertRange { range, reply })
            .await
    }

    pub async fn list_ranges(&self, job_id: &str) -> Result<Vec<RangeRecord>> {
        let job_id = job_id.to_string();
        self.call(|reply| Command::ListRanges { job_id, reply })
            .await
    }

    pub async fn upsert_resource(&self, resource: ResourceRecord) -> Result<()> {
        self.call(|reply| Command::UpsertResource { resource, reply })
            .await
    }

    pub async fn list_resources(&self, job_id: &str) -> Result<Vec<ResourceRecord>> {
        let job_id = job_id.to_string();
        self.call(|reply| Command::ListResources { job_id, reply })
            .await
    }

    pub async fn map_range_resource(
        &self,
        job_id: &str,
        range_id: &str,
        ordinal: usize,
        resource_key: &str,
    ) -> Result<()> {
        let job_id = job_id.to_string();
        let range_id = range_id.to_string();
        let resource_key = resource_key.to_string();
        self.call(|reply| Command::MapRangeResource {
            job_id,
            range_id,
            ordinal,
            resource_key,
            reply,
        })
        .await
    }

    /// Insert many range-resource mappings in one transaction.
    pub async fn map_range_resources(
        &self,
        job_id: &str,
        range_id: &str,
        entries: Vec<(usize, String)>,
    ) -> Result<()> {
        let job_id = job_id.to_string();
        let range_id = range_id.to_string();
        self.call(|reply| Command::MapRangeResources {
            job_id,
            range_id,
            entries,
            reply,
        })
        .await
    }

    pub async fn list_range_resources(&self, job_id: &str, range_id: &str) -> Result<Vec<String>> {
        let job_id = job_id.to_string();
        let range_id = range_id.to_string();
        self.call(|reply| Command::ListRangeResources {
            job_id,
            range_id,
            reply,
        })
        .await
    }

    pub async fn upsert_output(&self, output: OutputRecord) -> Result<()> {
        self.call(|reply| Command::UpsertOutput { output, reply })
            .await
    }

    pub async fn list_outputs(&self, job_id: &str) -> Result<Vec<OutputRecord>> {
        let job_id = job_id.to_string();
        self.call(|reply| Command::ListOutputs { job_id, reply })
            .await
    }

    pub async fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        let key = key.to_string();
        let value = value.to_string();
        self.call(|reply| Command::SetSetting { key, value, reply })
            .await
    }

    pub async fn get_setting(&self, key: &str) -> Result<Option<String>> {
        let key = key.to_string();
        self.call(|reply| Command::GetSetting { key, reply }).await
    }
}

fn migrate(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "PRAGMA journal_mode=WAL;
         PRAGMA synchronous=NORMAL;
         PRAGMA foreign_keys=ON;
         CREATE TABLE IF NOT EXISTS schema_migrations (
             version INTEGER PRIMARY KEY,
             applied_at TEXT NOT NULL DEFAULT (datetime('now'))
         );",
    )
    .map_err(|e| AppError::storage(format!("cannot initialize database: {e}")))?;
    let version: i64 = conn
        .query_row(
            "SELECT COALESCE(MAX(version), 0) FROM schema_migrations",
            [],
            |row| row.get(0),
        )
        .map_err(|e| AppError::storage(format!("cannot read schema version: {e}")))?;
    if version < 1 {
        conn.execute_batch(
            "BEGIN;
             CREATE TABLE jobs (
                 job_id TEXT PRIMARY KEY,
                 source_identity TEXT NOT NULL,
                 source_version TEXT NOT NULL,
                 quality TEXT NOT NULL,
                 output TEXT NOT NULL,
                 mode TEXT NOT NULL,
                 container TEXT NOT NULL,
                 destination TEXT NOT NULL,
                 state TEXT NOT NULL,
                 error_code TEXT,
                 error_message TEXT,
                 created_at TEXT NOT NULL DEFAULT (datetime('now')),
                 updated_at TEXT NOT NULL DEFAULT (datetime('now'))
             );
             CREATE TABLE ranges (
                 job_id TEXT NOT NULL REFERENCES jobs(job_id) ON DELETE CASCADE,
                 ordinal INTEGER NOT NULL,
                 range_id TEXT NOT NULL,
                 start_us INTEGER NOT NULL,
                 end_us INTEGER NOT NULL,
                 PRIMARY KEY (job_id, range_id)
             );
             CREATE TABLE resources (
                 job_id TEXT NOT NULL REFERENCES jobs(job_id) ON DELETE CASCADE,
                 resource_key TEXT NOT NULL,
                 uri_identity TEXT NOT NULL,
                 relative_path TEXT NOT NULL,
                 size INTEGER NOT NULL,
                 sha256 TEXT NOT NULL,
                 status TEXT NOT NULL,
                 track TEXT NOT NULL,
                 epoch INTEGER NOT NULL,
                 sequence INTEGER NOT NULL,
                 byte_range TEXT,
                 verified_at TEXT NOT NULL DEFAULT (datetime('now')),
                 PRIMARY KEY (job_id, resource_key)
             );
             CREATE TABLE range_resources (
                 job_id TEXT NOT NULL,
                 range_id TEXT NOT NULL,
                 ordinal INTEGER NOT NULL,
                 resource_key TEXT NOT NULL,
                 PRIMARY KEY (job_id, range_id, ordinal)
             );
             CREATE TABLE outputs (
                 job_id TEXT NOT NULL REFERENCES jobs(job_id) ON DELETE CASCADE,
                 output_id TEXT NOT NULL,
                 range_id TEXT,
                 path TEXT NOT NULL,
                 duration_us INTEGER,
                 sha256 TEXT,
                 state TEXT NOT NULL,
                 created_at TEXT NOT NULL DEFAULT (datetime('now')),
                 PRIMARY KEY (job_id, output_id)
             );
             CREATE TABLE settings (
                 key TEXT PRIMARY KEY,
                 value TEXT NOT NULL
             );
             INSERT INTO schema_migrations(version) VALUES (1);
             COMMIT;",
        )
        .map_err(|e| AppError::storage(format!("migration failed: {e}")))?;
    }
    Ok(())
}

fn worker_loop(conn: Connection, mut rx: mpsc::UnboundedReceiver<Command>) {
    while let Some(command) = rx.blocking_recv() {
        match command {
            Command::UpsertJob { job, reply } => {
                let result = conn
                    .execute(
                        "INSERT INTO jobs (job_id, source_identity, source_version, quality, output, mode, container, destination, state, error_code, error_message)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
                         ON CONFLICT(job_id) DO UPDATE SET
                           source_version=excluded.source_version,
                           quality=excluded.quality,
                           output=excluded.output,
                           mode=excluded.mode,
                           container=excluded.container,
                           destination=excluded.destination,
                           state=excluded.state,
                           error_code=excluded.error_code,
                           error_message=excluded.error_message,
                           updated_at=datetime('now')",
                        params![
                            job.job_id,
                            job.source_identity,
                            job.source_version,
                            job.quality,
                            job.output,
                            job.mode,
                            job.container,
                            job.destination,
                            job.state,
                            job.error_code,
                            job.error_message
                        ],
                    )
                    .map(|_| ())
                    .map_err(|e| AppError::storage(format!("cannot save job: {e}")));
                let _ = reply.send(result);
            }
            Command::UpdateJobState {
                job_id,
                state,
                error_code,
                error_message,
                reply,
            } => {
                let result = conn
                    .execute(
                        "UPDATE jobs SET state=?2, error_code=?3, error_message=?4, updated_at=datetime('now') WHERE job_id=?1",
                        params![job_id, state, error_code, error_message],
                    )
                    .map(|_| ())
                    .map_err(|e| AppError::storage(format!("cannot update job state: {e}")));
                let _ = reply.send(result);
            }
            Command::GetJob { job_id, reply } => {
                let result = conn
                    .query_row(
                        "SELECT job_id, source_identity, source_version, quality, output, mode, container, destination, state, error_code, error_message FROM jobs WHERE job_id=?1",
                        params![job_id],
                        map_job_row,
                    )
                    .optional()
                    .map_err(|e| AppError::storage(format!("cannot read job: {e}")));
                let _ = reply.send(result);
            }
            Command::ListJobs { reply } => {
                let result = (|| {
                    let mut stmt = conn
                        .prepare("SELECT job_id, source_identity, source_version, quality, output, mode, container, destination, state, error_code, error_message FROM jobs ORDER BY created_at DESC")
                        .map_err(|e| AppError::storage(format!("cannot list jobs: {e}")))?;
                    let rows = stmt
                        .query_map([], map_job_row)
                        .map_err(|e| AppError::storage(format!("cannot list jobs: {e}")))?;
                    let mut jobs = Vec::new();
                    for row in rows {
                        jobs.push(
                            row.map_err(|e| AppError::storage(format!("cannot read job: {e}")))?,
                        );
                    }
                    Ok(jobs)
                })();
                let _ = reply.send(result);
            }
            Command::UpsertRange { range, reply } => {
                let result = conn
                    .execute(
                        "INSERT INTO ranges (job_id, ordinal, range_id, start_us, end_us) VALUES (?1, ?2, ?3, ?4, ?5)
                         ON CONFLICT(job_id, range_id) DO UPDATE SET ordinal=excluded.ordinal, start_us=excluded.start_us, end_us=excluded.end_us",
                        params![
                            range.job_id,
                            range.ordinal as i64,
                            range.range_id,
                            range.start_us as i64,
                            range.end_us as i64
                        ],
                    )
                    .map(|_| ())
                    .map_err(|e| AppError::storage(format!("cannot save range: {e}")));
                let _ = reply.send(result);
            }
            Command::ListRanges { job_id, reply } => {
                let result = (|| {
                    let mut stmt = conn
                        .prepare("SELECT job_id, ordinal, range_id, start_us, end_us FROM ranges WHERE job_id=?1 ORDER BY ordinal")
                        .map_err(|e| AppError::storage(format!("cannot list ranges: {e}")))?;
                    let rows = stmt
                        .query_map(params![job_id], |row| {
                            Ok(RangeRecord {
                                job_id: row.get(0)?,
                                ordinal: row.get::<_, i64>(1)? as usize,
                                range_id: row.get(2)?,
                                start_us: row.get::<_, i64>(3)? as u64,
                                end_us: row.get::<_, i64>(4)? as u64,
                            })
                        })
                        .map_err(|e| AppError::storage(format!("cannot list ranges: {e}")))?;
                    let mut out = Vec::new();
                    for row in rows {
                        out.push(
                            row.map_err(|e| AppError::storage(format!("cannot read range: {e}")))?,
                        );
                    }
                    Ok(out)
                })();
                let _ = reply.send(result);
            }
            Command::UpsertResource { resource, reply } => {
                let result = conn
                    .execute(
                        "INSERT INTO resources (job_id, resource_key, uri_identity, relative_path, size, sha256, status, track, epoch, sequence, byte_range)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
                         ON CONFLICT(job_id, resource_key) DO UPDATE SET
                           uri_identity=excluded.uri_identity,
                           relative_path=excluded.relative_path,
                           size=excluded.size,
                           sha256=excluded.sha256,
                           status=excluded.status,
                           track=excluded.track,
                           epoch=excluded.epoch,
                           sequence=excluded.sequence,
                           byte_range=excluded.byte_range,
                           verified_at=datetime('now')",
                        params![
                            resource.job_id,
                            resource.resource_key,
                            resource.uri_identity,
                            resource.relative_path,
                            resource.size as i64,
                            resource.sha256,
                            resource.status,
                            resource.track,
                            resource.epoch as i64,
                            resource.sequence as i64,
                            resource.byte_range
                        ],
                    )
                    .map(|_| ())
                    .map_err(|e| AppError::storage(format!("cannot save resource: {e}")));
                let _ = reply.send(result);
            }
            Command::ListResources { job_id, reply } => {
                let result = (|| {
                    let mut stmt = conn
                        .prepare("SELECT job_id, resource_key, uri_identity, relative_path, size, sha256, status, track, epoch, sequence, byte_range FROM resources WHERE job_id=?1")
                        .map_err(|e| AppError::storage(format!("cannot list resources: {e}")))?;
                    let rows = stmt
                        .query_map(params![job_id], |row| {
                            Ok(ResourceRecord {
                                job_id: row.get(0)?,
                                resource_key: row.get(1)?,
                                uri_identity: row.get(2)?,
                                relative_path: row.get(3)?,
                                size: row.get::<_, i64>(4)? as u64,
                                sha256: row.get(5)?,
                                status: row.get(6)?,
                                track: row.get(7)?,
                                epoch: row.get::<_, i64>(8)? as u64,
                                sequence: row.get::<_, i64>(9)? as u64,
                                byte_range: row.get(10)?,
                            })
                        })
                        .map_err(|e| AppError::storage(format!("cannot list resources: {e}")))?;
                    let mut out = Vec::new();
                    for row in rows {
                        out.push(row.map_err(|e| {
                            AppError::storage(format!("cannot read resource: {e}"))
                        })?);
                    }
                    Ok(out)
                })();
                let _ = reply.send(result);
            }
            Command::MapRangeResource {
                job_id,
                range_id,
                ordinal,
                resource_key,
                reply,
            } => {
                let result = conn
                    .execute(
                        "INSERT OR REPLACE INTO range_resources (job_id, range_id, ordinal, resource_key) VALUES (?1, ?2, ?3, ?4)",
                        params![job_id, range_id, ordinal as i64, resource_key],
                    )
                    .map(|_| ())
                    .map_err(|e| AppError::storage(format!("cannot map range resource: {e}")));
                let _ = reply.send(result);
            }
            Command::MapRangeResources {
                job_id,
                range_id,
                entries,
                reply,
            } => {
                let result = (|| -> Result<()> {
                    let tx = conn.unchecked_transaction().map_err(|e| {
                        AppError::storage(format!("cannot start mapping transaction: {e}"))
                    })?;
                    {
                        let mut stmt = tx
                            .prepare("INSERT OR REPLACE INTO range_resources (job_id, range_id, ordinal, resource_key) VALUES (?1, ?2, ?3, ?4)")
                            .map_err(|e| AppError::storage(format!("cannot map range resources: {e}")))?;
                        for (ordinal, resource_key) in &entries {
                            stmt.execute(params![job_id, range_id, *ordinal as i64, resource_key])
                                .map_err(|e| {
                                    AppError::storage(format!("cannot map range resource: {e}"))
                                })?;
                        }
                    }
                    tx.commit().map_err(|e| {
                        AppError::storage(format!("cannot commit range mappings: {e}"))
                    })?;
                    Ok(())
                })();
                let _ = reply.send(result);
            }
            Command::ListRangeResources {
                job_id,
                range_id,
                reply,
            } => {
                let result = (|| {
                    let mut stmt = conn
                        .prepare("SELECT resource_key FROM range_resources WHERE job_id=?1 AND range_id=?2 ORDER BY ordinal")
                        .map_err(|e| AppError::storage(format!("cannot list range resources: {e}")))?;
                    let rows = stmt
                        .query_map(params![job_id, range_id], |row| row.get::<_, String>(0))
                        .map_err(|e| {
                            AppError::storage(format!("cannot list range resources: {e}"))
                        })?;
                    let mut out = Vec::new();
                    for row in rows {
                        out.push(row.map_err(|e| {
                            AppError::storage(format!("cannot read range resource: {e}"))
                        })?);
                    }
                    Ok(out)
                })();
                let _ = reply.send(result);
            }
            Command::UpsertOutput { output, reply } => {
                let result = conn
                    .execute(
                        "INSERT INTO outputs (job_id, output_id, range_id, path, duration_us, sha256, state)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                         ON CONFLICT(job_id, output_id) DO UPDATE SET
                           path=excluded.path, duration_us=excluded.duration_us, sha256=excluded.sha256, state=excluded.state",
                        params![
                            output.job_id,
                            output.output_id,
                            output.range_id,
                            output.path,
                            output.duration_us.map(|v| v as i64),
                            output.sha256,
                            output.state
                        ],
                    )
                    .map(|_| ())
                    .map_err(|e| AppError::storage(format!("cannot save output: {e}")));
                let _ = reply.send(result);
            }
            Command::ListOutputs { job_id, reply } => {
                let result = (|| {
                    let mut stmt = conn
                        .prepare("SELECT job_id, output_id, range_id, path, duration_us, sha256, state FROM outputs WHERE job_id=?1 ORDER BY output_id")
                        .map_err(|e| AppError::storage(format!("cannot list outputs: {e}")))?;
                    let rows = stmt
                        .query_map(params![job_id], |row| {
                            Ok(OutputRecord {
                                job_id: row.get(0)?,
                                output_id: row.get(1)?,
                                range_id: row.get(2)?,
                                path: row.get(3)?,
                                duration_us: row.get::<_, Option<i64>>(4)?.map(|v| v as u64),
                                sha256: row.get(5)?,
                                state: row.get(6)?,
                            })
                        })
                        .map_err(|e| AppError::storage(format!("cannot list outputs: {e}")))?;
                    let mut out = Vec::new();
                    for row in rows {
                        out.push(
                            row.map_err(|e| AppError::storage(format!("cannot read output: {e}")))?,
                        );
                    }
                    Ok(out)
                })();
                let _ = reply.send(result);
            }
            Command::SetSetting { key, value, reply } => {
                let result = conn
                    .execute(
                        "INSERT INTO settings (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                        params![key, value],
                    )
                    .map(|_| ())
                    .map_err(|e| AppError::storage(format!("cannot save setting: {e}")));
                let _ = reply.send(result);
            }
            Command::GetSetting { key, reply } => {
                let result = conn
                    .query_row(
                        "SELECT value FROM settings WHERE key=?1",
                        params![key],
                        |row| row.get::<_, String>(0),
                    )
                    .optional()
                    .map_err(|e| AppError::storage(format!("cannot read setting: {e}")));
                let _ = reply.send(result);
            }
        }
    }
}

fn map_job_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<JobRecord> {
    Ok(JobRecord {
        job_id: row.get(0)?,
        source_identity: row.get(1)?,
        source_version: row.get(2)?,
        quality: row.get(3)?,
        output: row.get(4)?,
        mode: row.get(5)?,
        container: row.get(6)?,
        destination: row.get(7)?,
        state: row.get(8)?,
        error_code: row.get(9)?,
        error_message: row.get(10)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn migrations_and_round_trip() {
        let dir = std::env::temp_dir().join(format!("kickdl-storage-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let storage = Storage::open(dir.join("state.sqlite3")).unwrap();
        let job = JobRecord {
            job_id: "job1".into(),
            source_identity: "http://127.0.0.1:8787/vod.m3u8".into(),
            source_version: "v1".into(),
            quality: "best".into(),
            output: "separate".into(),
            mode: "accurate".into(),
            container: "mp4".into(),
            destination: "./exports".into(),
            state: "queued".into(),
            error_code: None,
            error_message: None,
        };
        storage.upsert_job(job.clone()).await.unwrap();
        storage
            .update_job_state("job1", "downloading", None, None)
            .await
            .unwrap();
        let loaded = storage.get_job("job1").await.unwrap().unwrap();
        assert_eq!(loaded.state, "downloading");
        assert_eq!(loaded.source_identity, job.source_identity);
        storage
            .upsert_resource(ResourceRecord {
                job_id: "job1".into(),
                resource_key: "k1".into(),
                uri_identity: "http://127.0.0.1:8787/vod/media/seg-0001.ts".into(),
                relative_path: "resources/k1.ts".into(),
                size: 123,
                sha256: "abc".into(),
                status: "verified".into(),
                track: "video".into(),
                epoch: 0,
                sequence: 1,
                byte_range: None,
            })
            .await
            .unwrap();
        let resources = storage.list_resources("job1").await.unwrap();
        assert_eq!(resources.len(), 1);
        assert_eq!(resources[0].size, 123);
        storage.set_setting("theme", "dark").await.unwrap();
        assert_eq!(
            storage.get_setting("theme").await.unwrap().as_deref(),
            Some("dark")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
