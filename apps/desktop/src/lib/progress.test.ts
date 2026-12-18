import { describe, expect, test } from 'bun:test';
import { applyProgress, createThrottle, exportedFilePaths, formatBytes, outputPathsFromRecord, progressPercent, shouldEmit } from './progress';
import type { JobState, ProgressEvent } from '../types';

function event(overrides: Partial<ProgressEvent> = {}): ProgressEvent {
  return {
    job_id: 'job-1',
    revision: 1,
    stage: 'downloading',
    verified_resources: 1,
    total_resources: 10,
    bytes_downloaded: 100,
    bytes_total: 1000,
    speed_bps: null,
    eta_secs: null,
    ...overrides,
  };
}

function job(overrides: Partial<JobState> = {}): JobState {
  return {
    jobId: 'job-1',
    request: {
      source: 'fixture-vod-4h',
      quality: 'best',
      full: false,
      ranges: [{ id: 'A', start: '01:00:00', end: '02:00:00' }],
      output: 'separate',
      mode: 'accurate',
      dest: './exports',
      encoder: 'auto',
      fixture: true,
      fixtureBase: 'http://127.0.0.1:8787',
      allowLoopback: true,
    },
    stage: 'queued',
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
    ...overrides,
  };
}

describe('progress throttling', () => {
  test('sends state changes immediately and limits download updates to four per second', () => {
    const throttle = createThrottle(250);
    expect(shouldEmit(throttle, event({ stage: 'downloading', revision: 1 }), 0)).toBe(true);
    expect(shouldEmit(throttle, event({ stage: 'downloading', revision: 2 }), 100)).toBe(false);
    expect(shouldEmit(throttle, event({ stage: 'downloading', revision: 3 }), 249)).toBe(false);
    expect(shouldEmit(throttle, event({ stage: 'downloading', revision: 4 }), 250)).toBe(true);
    expect(shouldEmit(throttle, event({ stage: 'processing', revision: 5 }), 260)).toBe(true);
  });
});

describe('snapshot updates', () => {
  test('ignores stale revisions', () => {
    const current = job({ revision: 5, verified: 5, stage: 'downloading' });
    const next = applyProgress(current, event({ revision: 4, verified_resources: 1 }));
    expect(next).toBe(current);
  });

  test('applies newer revisions and clears errors', () => {
    const current = job({
      revision: 2,
      stage: 'downloading',
      error: { message: 'old error' },
    });
    const next = applyProgress(
      current,
      event({ revision: 3, verified_resources: 7, total_resources: 10, bytes_downloaded: 700 }),
    );
    expect(next.revision).toBe(3);
    expect(next.verified).toBe(7);
    expect(next.bytes).toBe(700);
    expect(next.error).toBeNull();
  });

  test('resets revision when a resumed process restarts at revision 1', () => {
    let current = job({ revision: 9, stage: 'downloading' });
    current = { ...current, revision: 0 };
    current = applyProgress(current, event({ revision: 1, stage: 'downloading' }));
    expect(current.revision).toBe(1);
  });

  test('keeps the paused flag during download updates and clears it on export stages', () => {
    const paused = job({ revision: 3, stage: 'downloading', paused: true });
    const stillPaused = applyProgress(paused, event({ revision: 4, stage: 'downloading' }));
    expect(stillPaused.paused).toBe(true);
    const exporting = applyProgress(stillPaused, event({ revision: 5, stage: 'processing' }));
    expect(exporting.paused).toBe(false);
  });

  test('computes percent and labels', () => {
    expect(progressPercent({ verified: 5, total: 10, bytes: 0, bytesTotal: null })).toBe(50);
    expect(progressPercent({ verified: 0, total: 0, bytes: 0, bytesTotal: null })).toBeNull();
    expect(formatBytes(null)).toBe('unknown');
    expect(formatBytes(1536)).toBe('1.5 KB');
  });

  test('extracts exported file paths from a job report', () => {
    expect(exportedFilePaths(null)).toEqual([]);
    expect(exportedFilePaths({ export: { files: [{ path: 'C:\\out\\clip.mp4' }, { path: '' }, { path: 3 }] } })).toEqual([
      'C:\\out\\clip.mp4',
    ]);
  });

  test('extracts output paths from a saved job record', () => {
    expect(outputPathsFromRecord(null)).toEqual([]);
    expect(outputPathsFromRecord({ outputs: [{ path: 'C:\\out\\clip.mp4' }, { path: '' }, { path: 3 }] })).toEqual([
      'C:\\out\\clip.mp4',
    ]);
  });
});
