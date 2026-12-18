import { invoke } from '@tauri-apps/api/core';
import type { ApiError, InspectPayload, JobRef, JobRequest, JobRecord, ProgressEvent } from './types';

export const isTauri = (): boolean =>
  typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;

function requireTauri(command: string): void {
  if (!isTauri()) {
    throw {
      code: 'desktop_shell_required',
      message: `Command "${command}" needs the Tauri desktop shell.`,
      recovery: 'Run "bun run tauri dev" instead of opening the Vite page in a browser.',
    } satisfies ApiError;
  }
}

export async function inspectSource(payload: InspectPayload): Promise<unknown> {
  requireTauri('inspect');
  return invoke('inspect', { payload });
}

export async function planJob(payload: JobRequest): Promise<unknown> {
  requireTauri('plan');
  return invoke('plan', { payload });
}

export async function enqueueJob(payload: JobRequest): Promise<{ ok: boolean; jobId: string }> {
  requireTauri('enqueue');
  return invoke('enqueue', { payload });
}

export async function resumeJob(payload: JobRequest, jobId: string): Promise<{ ok: boolean; jobId: string }> {
  requireTauri('resume');
  return invoke('resume', { payload, jobId });
}

export async function retryJob(payload: JobRequest, jobId: string): Promise<{ ok: boolean; jobId: string }> {
  requireTauri('retry');
  return invoke('retry', { payload, jobId });
}

export async function pauseJob(ref: JobRef): Promise<unknown> {
  requireTauri('pause');
  return invoke('pause', { payload: ref });
}

export async function cancelJob(ref: JobRef): Promise<unknown> {
  requireTauri('cancel');
  return invoke('cancel', { payload: ref });
}

export async function listJobs(dest: string): Promise<JobRecord[]> {
  requireTauri('list_jobs');
  const result = (await invoke('list_jobs', { payload: { dest } })) as { jobs?: JobRecord[] };
  return result.jobs ?? [];
}

export async function cliInfo(): Promise<{ path: string; exists: boolean }> {
  requireTauri('cli_info');
  return invoke('cli_info');
}

export async function openOutputFolder(path: string): Promise<unknown> {
  requireTauri('open_output_folder');
  return invoke('open_output_folder', { path });
}

export function onProgress(handler: (event: ProgressEvent) => void): () => void {
  if (!isTauri()) return () => {};
  let unlisten: (() => void) | null = null;
  let cancelled = false;
  import('@tauri-apps/api/event').then(({ listen }) => {
    listen<ProgressEvent>('job-progress', (e) => handler(e.payload)).then((fn) => {
      if (cancelled) fn();
      else unlisten = fn;
    });
  });
  return () => {
    cancelled = true;
    if (unlisten) unlisten();
  };
}

export function onFinished(handler: (event: { jobId: string; ok: boolean; report?: unknown; error?: ApiError }) => void): () => void {
  if (!isTauri()) return () => {};
  let unlisten: (() => void) | null = null;
  let cancelled = false;
  import('@tauri-apps/api/event').then(({ listen }) => {
    listen<{ jobId: string; ok: boolean; report?: unknown; error?: ApiError }>('job-finished', (e) => handler(e.payload)).then((fn) => {
      if (cancelled) fn();
      else unlisten = fn;
    });
  });
  return () => {
    cancelled = true;
    if (unlisten) unlisten();
  };
}

export function errorMessage(err: unknown): ApiError {
  if (typeof err === 'object' && err !== null) {
    const anyErr = err as Record<string, unknown>;
    const raw = anyErr.error && typeof anyErr.error === 'object' ? (anyErr.error as Record<string, unknown>) : anyErr;
    return {
      code: typeof raw.code === 'string' ? raw.code : undefined,
      kind: typeof raw.kind === 'string' ? raw.kind : undefined,
      message: typeof raw.message === 'string' ? raw.message : String(err),
      recovery: typeof raw.recovery === 'string' ? raw.recovery : undefined,
      retryable: typeof raw.retryable === 'boolean' ? raw.retryable : undefined,
    };
  }
  return { message: String(err) };
}
