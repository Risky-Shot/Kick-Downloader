import { useState } from 'react';
import { FolderOpen, Inbox, Pause, Play, RefreshCw, X } from 'lucide-react';
import * as api from '../api';
import { useStore } from '../store';
import { exportedFilePaths, formatBytes, formatDuration, progressPercent } from '../lib/progress';
import { Badge, Button, EmptyState, ErrorBox, JsonBlock, Panel } from '../components/ui';
import type { ApiError, JobState } from '../types';

function stageTone(stage: string): 'gray' | 'green' | 'red' | 'amber' | 'blue' {
  if (stage === 'completed') return 'green';
  if (stage === 'failed' || stage === 'cancelled') return 'red';
  if (stage === 'paused' || stage === 'needs-input' || stage === 'needs_input' || stage === 'interrupted') return 'amber';
  if (stage === 'queued' || stage === 'rehydrating') return 'gray';
  return 'blue';
}

function JobCard({ job }: { job: JobState }) {
  const pause = useStore((s) => s.pause);
  const resume = useStore((s) => s.resume);
  const cancelJob = useStore((s) => s.cancelJob);
  const retry = useStore((s) => s.retry);
  const removeJob = useStore((s) => s.removeJob);
  const [openError, setOpenError] = useState<ApiError | null>(null);

  const percent = job.stage === 'completed' ? 100 : progressPercent(job);
  const ranges = job.request.ranges ?? [];
  const outputPaths = job.outputPaths?.length ? job.outputPaths : exportedFilePaths(job.report);
  const canOpenFolder = job.stage === 'completed' && outputPaths.length > 0;
  const active = ['resolving', 'planning', 'downloading', 'processing', 'validating'].includes(job.stage);
  const exportStage = ['processing', 'validating'].includes(job.stage);
  const failed = job.stage === 'failed' || job.stage === 'cancelled' || job.stage === 'interrupted';
  const canPause = job.stage === 'downloading' && !job.paused;
  const canResume = job.paused;

  const openFolder = async () => {
    if (!outputPaths[0]) return;
    setOpenError(null);
    try {
      await api.openOutputFolder(outputPaths[0]);
    } catch (err) {
      setOpenError(api.errorMessage(err));
    }
  };

  return (
    <div className="rounded-2xl bg-muted/30 p-4 ring-1 ring-inset ring-border/60">
      <div className="flex flex-wrap items-center justify-between gap-2.5">
        <div className="min-w-0">
          <div className="truncate text-sm font-medium text-foreground" title="Source link for this job.">
            {job.request.source}
          </div>
          <div className="mt-0.5 font-mono text-xs text-muted-foreground" title="Unique ID for this job.">
            {job.jobId}
          </div>
        </div>
        <div className="flex flex-wrap items-center gap-1.5">
          <Badge text={job.stage} tone={stageTone(job.stage)} title="Current stage of this job." />
          {active ? (
            <>
              {canPause ? (
                <Button
                  variant="secondary"
                  size="sm"
                  onClick={() => void pause(job.jobId)}
                  title="Pause this job. New pieces stop and the current piece finishes."
                >
                  <Pause aria-hidden="true" />
                  Pause
                </Button>
              ) : null}
              {canResume ? (
                <Button
                  size="sm"
                  onClick={() => void resume(job.jobId)}
                  title="Continue this job from the downloaded parts."
                >
                  <Play aria-hidden="true" />
                  Resume
                </Button>
              ) : null}
              <Button
                variant="danger"
                size="sm"
                onClick={() => void cancelJob(job.jobId)}
                title="Stop this job now. Downloaded parts are kept for Retry."
              >
                <X aria-hidden="true" />
                Cancel
              </Button>
            </>
          ) : null}
          {failed ? (
            <Button
              variant="secondary"
              size="sm"
              onClick={() => void retry(job.jobId)}
              title="Run this job again. Already downloaded parts are reused."
            >
              <RefreshCw aria-hidden="true" />
              Retry
            </Button>
          ) : null}
          {!active && job.stage !== 'completed' ? (
            <Button
              variant="secondary"
              size="sm"
              onClick={() => void resume(job.jobId)}
              title="Continue this job from its saved state."
            >
              <Play aria-hidden="true" />
              Resume
            </Button>
          ) : null}
          {canOpenFolder ? (
            <Button
              variant="secondary"
              size="sm"
              onClick={() => void openFolder()}
              title="Open the folder with the exported file."
            >
              <FolderOpen aria-hidden="true" />
              Open folder
            </Button>
          ) : null}
          {!active ? (
            <Button
              variant="outline"
              size="sm"
              onClick={() => removeJob(job.jobId)}
              title="Hide this card. Files on your computer are not deleted."
            >
              Remove
            </Button>
          ) : null}
        </div>
      </div>

      <div className="mt-3 grid gap-1.5 rounded-2xl bg-card/70 px-3.5 py-2.5 text-xs text-muted-foreground ring-1 ring-inset ring-border/50 md:grid-cols-3">
        <div>
          {job.request.full ? 'Full source' : `${ranges.length} ${ranges.length === 1 ? 'range' : 'ranges'}`} · {job.request.output} · {job.request.mode}
        </div>
        {job.total > 0 || job.bytes > 0 ? (
          <div title="Downloaded pieces out of total pieces, and bytes downloaded.">
            Download: {job.verified}/{job.total || '?'} pieces · {formatBytes(job.bytes)}
            {job.bytesTotal ? ` / ${formatBytes(job.bytesTotal)}` : ''}
          </div>
        ) : job.stage === 'completed' && outputPaths.length > 0 ? (
          <div title="Exported files from this job.">Files: {outputPaths.length}</div>
        ) : null}
        {job.stage !== 'completed' ? (
          <div title="Current speed and estimated time left.">
            Speed: {job.speed ? `${formatBytes(job.speed)}/s` : 'unknown'} · ETA: {formatDuration(job.eta)}
          </div>
        ) : null}
      </div>

      {!job.request.full && ranges.length > 0 ? (
        <div className="mt-2 rounded-2xl bg-card/70 px-3.5 py-2.5 text-xs text-muted-foreground ring-1 ring-inset ring-border/50">
          <span className="font-medium text-foreground">Ranges:</span>
          <div className="mt-1 flex flex-wrap gap-x-4 gap-y-1 font-mono text-foreground/80">
            {ranges.map((range, index) => (
              <span key={`${range.id}-${index}`}>
                {range.id}: start {range.start} · end {range.end}
              </span>
            ))}
          </div>
        </div>
      ) : null}

      <div className="mt-3">
        <div className="h-1.5 w-full overflow-hidden rounded-full bg-muted" title="Download progress.">
          <div
            className={`h-full rounded-full ${
              job.stage === 'completed'
                ? 'bg-primary'
                : job.paused
                  ? 'bg-amber-300'
                  : failed
                    ? 'bg-destructive'
                    : 'bg-primary'
            }`}
            style={{ width: `${job.stage === 'completed' ? 100 : (percent ?? 0)}%` }}
          />
        </div>
        <div className="mt-1.5 flex justify-between gap-3 text-xs text-muted-foreground">
          <span>Download progress{percent !== null ? `: ${percent}%` : ''}</span>
          <span className="text-right">
            {exportStage
              ? `Export stage: ${job.stage}${job.message ? ` — ${job.message}` : ''}`
              : job.message ?? ''}
          </span>
        </div>
      </div>

      {job.error ? (
        <div className="mt-3">
          <ErrorBox error={job.error} />
        </div>
      ) : null}

      {openError ? (
        <div className="mt-3">
          <ErrorBox error={openError} />
        </div>
      ) : null}

      {job.report ? (
        <details className="mt-3">
          <summary
            className="w-fit cursor-pointer text-xs font-medium text-muted-foreground transition-colors hover:text-foreground"
            title="Show the final job details as JSON."
          >
            Show final report
          </summary>
          <div className="mt-2">
            <JsonBlock value={job.report} />
          </div>
        </details>
      ) : null}
    </div>
  );
}

export function QueueScreen() {
  const jobs = useStore((s) => s.jobs);
  const jobOrder = useStore((s) => s.jobOrder);
  const ordered = jobOrder.map((id) => jobs[id]).filter(Boolean);

  return (
    <Panel
      title="Queue"
      tip="Active and finished jobs for this session. Pause stops new pieces. Cancel stops the job. Retry reuses downloaded parts."
    >
      {ordered.length === 0 ? (
        <EmptyState icon={<Inbox aria-hidden="true" />}>
          No jobs yet. Download a Kick VOD from the Source tab.
        </EmptyState>
      ) : (
        <div className="space-y-3">
          {ordered.map((job) => (
            <JobCard key={job.jobId} job={job} />
          ))}
        </div>
      )}
    </Panel>
  );
}
