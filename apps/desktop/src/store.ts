import { create } from 'zustand';
import * as api from './api';
import { applyProgress, exportedFilePaths, outputPathsFromRecord } from './lib/progress';
import type {
  ApiError,
  InspectPayload,
  JobFinished,
  JobRecord,
  JobRequest,
  JobState,
  ProgressEvent,
  Settings,
} from './types';

export type Tab = 'source' | 'queue' | 'history' | 'settings';

const SETTINGS_KEY = 'kickdl.settings.v1';
const QUEUE_KEY = 'kickdl.queue.v1';

export const defaultSettings: Settings = {
  dest: './exports',
  fixture: true,
  fixtureBase: 'http://127.0.0.1:8787',
  allowLoopback: true,
  defaultQuality: 'best',
  defaultOutput: 'separate',
  defaultMode: 'fast',
  defaultEncoder: 'auto',
};

function readStorage<T>(key: string, fallback: T): T {
  try {
    if (typeof localStorage === 'undefined') return fallback;
    const raw = localStorage.getItem(key);
    if (!raw) return fallback;
    return { ...fallback, ...(JSON.parse(raw) as object) } as T;
  } catch {
    return fallback;
  }
}

function readQueue(): Record<string, JobRequest> {
  try {
    if (typeof localStorage === 'undefined') return {};
    const raw = localStorage.getItem(QUEUE_KEY);
    return raw ? (JSON.parse(raw) as Record<string, JobRequest>) : {};
  } catch {
    return {};
  }
}

function writeStorage(key: string, value: unknown): void {
  try {
    if (typeof localStorage === 'undefined') return;
    localStorage.setItem(key, JSON.stringify(value));
  } catch {
    // Storage can be unavailable; the app still works for the session.
  }
}

export function makeJobState(jobId: string, request: JobRequest, stage = 'queued'): JobState {
  return {
    jobId,
    request,
    stage,
    revision: 0,
    verified: 0,
    total: 0,
    bytes: 0,
    bytesTotal: null,
    speed: null,
    eta: null,
    message: null,
    error: null,
    report: null,
    outputPaths: [],
    paused: false,
  };
}

interface AppStore {
  settings: Settings;
  tab: Tab;
  inspectResult: unknown;
  inspectError: ApiError | null;
  inspectBusy: boolean;
  planResult: unknown;
  planError: ApiError | null;
  planBusy: boolean;
  jobs: Record<string, JobState>;
  jobOrder: string[];
  history: JobRecord[];
  historyError: ApiError | null;
  historyBusy: boolean;
  cli: { path: string; exists: boolean } | null;
  setTab: (tab: Tab) => void;
  updateSettings: (patch: Partial<Settings>) => void;
  loadCliInfo: () => Promise<void>;
  runInspect: (payload: InspectPayload) => Promise<void>;
  runPlan: (request: JobRequest) => Promise<void>;
  clearInspect: () => void;
  clearPlan: () => void;
  enqueue: (request: JobRequest) => Promise<string | null>;
  pause: (jobId: string) => Promise<void>;
  resume: (jobId: string) => Promise<void>;
  cancelJob: (jobId: string) => Promise<void>;
  retry: (jobId: string) => Promise<void>;
  removeJob: (jobId: string) => void;
  refreshHistory: (dest?: string) => Promise<void>;
  rehydrate: () => Promise<void>;
  handleProgress: (event: ProgressEvent) => void;
  handleFinished: (event: JobFinished) => void;
}

function persistJobs(jobs: Record<string, JobState>): void {
  const requests: Record<string, JobRequest> = {};
  for (const [id, job] of Object.entries(jobs)) requests[id] = job.request;
  writeStorage(QUEUE_KEY, requests);
}

function updateJob(
  jobs: Record<string, JobState>,
  jobId: string,
  patch: Partial<JobState>,
): Record<string, JobState> {
  const current = jobs[jobId];
  if (!current) return jobs;
  return { ...jobs, [jobId]: { ...current, ...patch } };
}

export const useStore = create<AppStore>((set, get) => {
  const initialSettings = readStorage<Settings>(SETTINGS_KEY, defaultSettings);
  const initialRequests = readQueue();
  const initialJobs: Record<string, JobState> = {};
  const initialOrder: string[] = [];
  for (const [id, request] of Object.entries(initialRequests)) {
    initialJobs[id] = makeJobState(id, request, 'rehydrating');
    initialOrder.push(id);
  }

  const spawnError = (jobId: string, err: unknown): void => {
    const error = api.errorMessage(err);
    set((s) => ({
      jobs: updateJob(s.jobs, jobId, {
        stage: error.code === 'cancelled' ? 'cancelled' : 'failed',
        error,
      }),
    }));
  };

  return {
    settings: initialSettings,
    tab: 'source',
    inspectResult: null,
    inspectError: null,
    inspectBusy: false,
    planResult: null,
    planError: null,
    planBusy: false,
    jobs: initialJobs,
    jobOrder: initialOrder,
    history: [],
    historyError: null,
    historyBusy: false,
    cli: null,

    setTab: (tab) => set({ tab }),

    updateSettings: (patch) => {
      const settings = { ...get().settings, ...patch };
      writeStorage(SETTINGS_KEY, settings);
      set({ settings });
    },

    loadCliInfo: async () => {
      try {
        const info = await api.cliInfo();
        set({ cli: info });
      } catch {
        set({ cli: null });
      }
    },

    runInspect: async (payload) => {
      set({ inspectBusy: true, inspectError: null, inspectResult: null });
      try {
        const result = await api.inspectSource(payload);
        set({ inspectResult: result, inspectBusy: false });
      } catch (err) {
        set({ inspectError: api.errorMessage(err), inspectBusy: false });
      }
    },

    runPlan: async (request) => {
      set({ planBusy: true, planError: null, planResult: null });
      try {
        const result = await api.planJob(request);
        set({ planResult: result, planBusy: false });
      } catch (err) {
        set({ planError: api.errorMessage(err), planBusy: false });
      }
    },

    clearInspect: () => set({ inspectResult: null, inspectError: null }),
    clearPlan: () => set({ planResult: null, planError: null }),

    enqueue: async (request) => {
      try {
        const result = await api.enqueueJob(request);
        const jobId = result.jobId;
        set((s) => {
          const jobs = { ...s.jobs, [jobId]: makeJobState(jobId, request, 'downloading') };
          persistJobs(jobs);
          const jobOrder = s.jobOrder.includes(jobId) ? s.jobOrder : [jobId, ...s.jobOrder];
          return { jobs, jobOrder, tab: 'queue' };
        });
        return jobId;
      } catch (err) {
        set({ planError: api.errorMessage(err) });
        return null;
      }
    },

    pause: async (jobId) => {
      const job = get().jobs[jobId];
      if (!job) return;
      try {
        await api.pauseJob({ dest: job.request.dest, jobId });
        set((s) => ({
          jobs: updateJob(s.jobs, jobId, {
            paused: true,
            message: 'Pausing after the current piece finishes.',
          }),
        }));
      } catch (err) {
        spawnError(jobId, err);
      }
    },

    resume: async (jobId) => {
      const job = get().jobs[jobId];
      if (!job) return;
      try {
        const result = await api.resumeJob(job.request, jobId);
        set((s) => ({
          jobs: updateJob(s.jobs, result.jobId, {
            stage: 'downloading',
            revision: 0,
            error: null,
            paused: false,
            message: 'Resuming.',
          }),
        }));
      } catch (err) {
        spawnError(jobId, err);
      }
    },

    cancelJob: async (jobId) => {
      const job = get().jobs[jobId];
      if (!job) return;
      try {
        await api.cancelJob({ dest: job.request.dest, jobId });
        set((s) => ({
          jobs: updateJob(s.jobs, jobId, { message: 'Cancel requested.' }),
        }));
      } catch (err) {
        spawnError(jobId, err);
      }
    },

    retry: async (jobId) => {
      const job = get().jobs[jobId];
      if (!job) return;
      try {
        const result = await api.retryJob(job.request, jobId);
        set((s) => ({
          jobs: updateJob(s.jobs, result.jobId, {
            stage: 'downloading',
            revision: 0,
            error: null,
            paused: false,
            report: null,
            outputPaths: [],
            message: 'Retrying with already downloaded parts.',
          }),
        }));
      } catch (err) {
        spawnError(jobId, err);
      }
    },

    removeJob: (jobId) => {
      set((s) => {
        const jobs = { ...s.jobs };
        delete jobs[jobId];
        persistJobs(jobs);
        return { jobs, jobOrder: s.jobOrder.filter((id) => id !== jobId) };
      });
    },

    refreshHistory: async (dest) => {
      const target = dest ?? get().settings.dest;
      set({ historyBusy: true, historyError: null });
      try {
        const history = await api.listJobs(target);
        set({ history, historyBusy: false });
      } catch (err) {
        set({ historyError: api.errorMessage(err), historyBusy: false });
      }
    },

    rehydrate: async () => {
      const { jobs } = get();
      const dests = new Set<string>();
      for (const job of Object.values(jobs)) dests.add(job.request.dest);
      for (const dest of dests) {
        try {
          const records = await api.listJobs(dest);
          set((s) => {
            const next = { ...s.jobs };
            for (const [id, job] of Object.entries(next)) {
              if (job.request.dest !== dest) continue;
              const record = records.find((r) => r.job_id === id);
              if (!record) {
                if (job.stage === 'rehydrating') {
                  next[id] = { ...job, stage: 'interrupted', message: 'No saved record was found for this job.' };
                }
                continue;
              }
              if (job.stage === 'rehydrating') {
                const stage = record.state === 'completed' ? 'completed' : record.state;
                next[id] = {
                  ...job,
                  stage,
                  outputPaths: stage === 'completed' ? outputPathsFromRecord(record) : [],
                  paused: Boolean(record.paused) && record.state === 'downloading',
                  message: record.paused
                    ? 'Paused in an earlier session. Use Resume to continue.'
                    : stage === 'completed'
                      ? 'Completed in an earlier session.'
                      : `Last saved state: ${record.state}.`,
                };
              }
            }
            return { jobs: next };
          });
        } catch {
          set((s) => {
            const next = { ...s.jobs };
            for (const [id, job] of Object.entries(next)) {
              if (job.request.dest === dest && job.stage === 'rehydrating') {
                next[id] = { ...job, stage: 'interrupted', message: 'Could not read saved jobs for this folder.' };
              }
            }
            return { jobs: next };
          });
        }
      }
    },

    handleProgress: (event) => {
      set((s) => {
        const job = s.jobs[event.job_id];
        if (!job) return {};
        return { jobs: { ...s.jobs, [event.job_id]: applyProgress(job, event) } };
      });
    },

    handleFinished: (event) => {
      set((s) => {
        const job = s.jobs[event.jobId];
        if (!job) return {};
        const error = event.error ?? null;
        const stage = event.ok
          ? 'completed'
          : error?.code === 'cancelled' || error?.kind === 'Cancelled'
            ? 'cancelled'
            : 'failed';
        const report = event.report ?? job.report;
        return {
          jobs: {
            ...s.jobs,
            [event.jobId]: {
              ...job,
              stage,
              paused: false,
              error: event.ok ? null : error,
              report,
              outputPaths: event.ok ? exportedFilePaths(report) : job.outputPaths,
              message: event.ok ? 'Finished.' : (error?.message ?? 'Job failed.'),
            },
          },
        };
      });
    },
  };
});
