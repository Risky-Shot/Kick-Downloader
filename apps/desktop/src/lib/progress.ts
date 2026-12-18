import type { JobState, ProgressEvent } from '../types';

export interface ThrottleState {
  lastEmitMs: number;
  lastStage: string;
  minIntervalMs: number;
}

export function createThrottle(minIntervalMs = 250): ThrottleState {
  return { lastEmitMs: -Infinity, lastStage: '', minIntervalMs };
}

/**
 * Decide whether a progress event should be sent to the UI.
 * State changes are immediate; other updates are limited to 4 per second.
 */
export function shouldEmit(state: ThrottleState, event: ProgressEvent, nowMs: number): boolean {
  if (event.stage !== state.lastStage) {
    state.lastStage = event.stage;
    state.lastEmitMs = nowMs;
    return true;
  }
  if (nowMs - state.lastEmitMs >= state.minIntervalMs) {
    state.lastEmitMs = nowMs;
    return true;
  }
  return false;
}

const TERMINAL_STAGES = new Set(['completed', 'failed', 'cancelled', 'needs_input', 'needs-input']);

export function isTerminalStage(stage: string): boolean {
  return TERMINAL_STAGES.has(stage);
}

/** Apply a progress event to a job snapshot. Stale revisions are ignored. */
export function applyProgress(job: JobState, event: ProgressEvent): JobState {
  if (event.revision <= job.revision) return job;
  return {
    ...job,
    stage: event.stage,
    revision: event.revision,
    verified: event.verified_resources,
    total: event.total_resources,
    bytes: event.bytes_downloaded,
    bytesTotal: event.bytes_total,
    speed: event.speed_bps,
    eta: event.eta_secs,
    message: event.message ?? null,
    error: null,
    paused: event.stage === 'downloading' ? job.paused : false,
  };
}

export function progressPercent(job: Pick<JobState, 'verified' | 'total' | 'bytes' | 'bytesTotal'>): number | null {
  if (job.total > 0) return Math.min(100, Math.round((job.verified / job.total) * 100));
  if (job.bytesTotal && job.bytesTotal > 0) {
    return Math.min(100, Math.round((job.bytes / job.bytesTotal) * 100));
  }
  return null;
}

export function exportedFilePaths(report: unknown): string[] {
  if (typeof report !== 'object' || report === null) return [];
  const exportValue = (report as Record<string, unknown>).export;
  if (typeof exportValue !== 'object' || exportValue === null) return [];
  const files = (exportValue as Record<string, unknown>).files;
  if (!Array.isArray(files)) return [];
  const paths: string[] = [];
  for (const file of files) {
    if (typeof file !== 'object' || file === null) continue;
    const path = (file as Record<string, unknown>).path;
    if (typeof path === 'string' && path.trim().length > 0) paths.push(path);
  }
  return paths;
}

export function outputPathsFromRecord(record: { outputs?: Array<{ path?: unknown }> } | null | undefined): string[] {
  if (!record || !Array.isArray(record.outputs)) return [];
  const paths: string[] = [];
  for (const output of record.outputs) {
    if (typeof output !== 'object' || output === null) continue;
    const path = output.path;
    if (typeof path === 'string' && path.trim().length > 0) paths.push(path);
  }
  return paths;
}

export function formatBytes(bytes: number | null | undefined): string {
  if (bytes === null || bytes === undefined) return 'unknown';
  if (bytes < 1024) return `${bytes} B`;
  const units = ['KB', 'MB', 'GB', 'TB'];
  let value = bytes;
  let unit = -1;
  do {
    value /= 1024;
    unit++;
  } while (value >= 1024 && unit < units.length - 1);
  return `${value.toFixed(value >= 100 ? 0 : 1)} ${units[unit]}`;
}

export function formatDuration(seconds: number | null | undefined): string {
  if (seconds === null || seconds === undefined) return 'unknown';
  const s = Math.max(0, Math.round(seconds));
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const sec = s % 60;
  if (h > 0) return `${h}h ${m}m ${sec}s`;
  if (m > 0) return `${m}m ${sec}s`;
  return `${sec}s`;
}
