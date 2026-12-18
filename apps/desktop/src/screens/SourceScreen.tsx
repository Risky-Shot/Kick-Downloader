import { useEffect, useMemo, useState } from 'react';
import { Download, Play, Search, Video } from 'lucide-react';
import { useStore } from '../store';
import { validateRanges } from '../lib/ranges';
import { formatBytes, formatDuration } from '../lib/progress';
import { RangeList, RangeTimeline } from '../components/RangeEditor';
import { PreviewPlayer } from '../components/PreviewPlayer';
import {
  previewPlaylistUrl,
  previewSeekSeconds,
  previewVariantHeights,
  type PreviewSeekRequest,
} from '../lib/preview';
import {
  Button,
  ErrorBox,
  Field,
  InfoTip,
  JsonBlock,
  NativeSelect,
  Notice,
  Panel,
  inputClass,
} from '../components/ui';
import type { JobRequest, RangeInput } from '../types';

function inspectDurationUs(result: unknown): number | null {
  if (typeof result === 'object' && result !== null) {
    const value = (result as Record<string, unknown>).duration_us;
    if (typeof value === 'number' && Number.isFinite(value)) return value;
  }
  return null;
}

function unsupportedSourceMessage(raw: string): string | null {
  const value = raw.trim();
  if (!value) return null;
  if (
    /^file:/i.test(value) ||
    /^[a-zA-Z]:[\\/]/.test(value) ||
    /^\\\\/.test(value) ||
    /^\.{1,2}[\\/]/.test(value) ||
    value.startsWith('/')
  ) {
    return 'Use a public Kick VOD link instead.';
  }
  if (/^https?:\/\/(www\.)?kick\.com\/[^\s/?#]+\/?$/i.test(value)) {
    return 'This is a channel link. Open a VOD and paste its link instead.';
  }
  return null;
}

const QUALITY_TIP =
  'Choose video quality. best picks the highest variant and worst picks the lowest. Height choices come from the inspected link.';

const OUTPUT_TIP =
  'Separate MP4 files creates one file for each range. One merged MP4 joins all ranges into a single file in the order shown.';

const MODE_TIP =
  'Accurate re-encodes at exact start and end times. Fast copies from the nearest keyframe and can include extra footage.';

const ENCODER_TIP =
  'Encoder used for accurate trimming. Auto uses NVIDIA NVENC when available, then falls back to CPU. CPU always works. NVENC needs a supported NVIDIA GPU.';

function PreviewPlaceholder() {
  return (
    <div className="relative min-h-0 flex-1 overflow-hidden rounded-2xl bg-black ring-1 ring-foreground/10">
      <div className="absolute inset-0 flex items-center justify-center">
        <div className="flex size-12 items-center justify-center rounded-2xl bg-muted/40 text-muted-foreground ring-1 ring-inset ring-border/60">
          <Video aria-hidden="true" className="size-5" />
        </div>
        <span className="sr-only">No preview loaded</span>
      </div>
    </div>
  );
}

export function SourceScreen() {
  const settings = useStore((s) => s.settings);
  const inspectResult = useStore((s) => s.inspectResult);
  const inspectError = useStore((s) => s.inspectError);
  const inspectBusy = useStore((s) => s.inspectBusy);
  const planResult = useStore((s) => s.planResult);
  const planError = useStore((s) => s.planError);
  const planBusy = useStore((s) => s.planBusy);
  const runInspect = useStore((s) => s.runInspect);
  const runPlan = useStore((s) => s.runPlan);
  const enqueue = useStore((s) => s.enqueue);

  const [source, setSource] = useState('');
  const [quality, setQuality] = useState(settings.defaultQuality);
  const [full, setFull] = useState(false);
  const [rows, setRows] = useState<RangeInput[]>([]);
  const [output, setOutput] = useState(settings.defaultOutput);
  const [mode, setMode] = useState(settings.defaultMode);
  const [encoder, setEncoder] = useState(settings.defaultEncoder);
  const [dest, setDest] = useState(settings.dest);
  const [name, setName] = useState('');
  const [previewSeek, setPreviewSeek] = useState<PreviewSeekRequest | null>(null);

  const durationUs = inspectDurationUs(inspectResult);
  const previewUrl = previewPlaylistUrl(inspectResult);
  const variantHeights = useMemo(() => previewVariantHeights(inspectResult), [inspectResult]);
  const qualityOptions = useMemo(() => {
    if (!inspectResult) return ['best', 'worst', '720p', '1080p'];
    return ['best', 'worst', ...variantHeights.map((height) => `${height}p`)];
  }, [inspectResult, variantHeights]);
  useEffect(() => {
    if (!inspectResult || qualityOptions.includes(quality)) return;
    setQuality(qualityOptions.includes(settings.defaultQuality) ? settings.defaultQuality : 'best');
  }, [inspectResult, quality, qualityOptions, settings.defaultQuality]);
  const validation = useMemo(() => validateRanges(rows, durationUs), [rows, durationUs]);
  const sourceError = useMemo(() => unsupportedSourceMessage(source), [source]);

  const handleRangeSeek = (raw: string) => {
    const seconds = previewSeekSeconds(raw);
    if (seconds === null) return;
    setPreviewSeek((prev) => ({ seconds, token: (prev?.token ?? 0) + 1 }));
  };

  const basePayload = () => ({
    quality,
    full,
    output,
    mode,
    dest,
    name: name.trim() || undefined,
    encoder,
    fixture: settings.fixture,
    fixtureBase: settings.fixtureBase,
    allowLoopback: settings.allowLoopback,
  });

  const buildRequest = (): JobRequest | null => {
    if (!source.trim() || sourceError) return null;
    if (!full && validation.validRanges.length === 0) return null;
    return {
      source: source.trim(),
      ...basePayload(),
      ranges: full ? [] : validation.validRanges,
    };
  };

  const onInspect = () => {
    if (!source.trim() || sourceError) return;
    void runInspect({
      source: source.trim(),
      // Inspect needs a selectable variant; "best" always succeeds before the
      // source variants are known.
      quality: 'best',
      fixture: settings.fixture,
      fixtureBase: settings.fixtureBase,
      allowLoopback: settings.allowLoopback,
    });
  };

  const onPlan = () => {
    const request = buildRequest();
    if (request) void runPlan(request);
  };

  const onDownload = () => {
    const request = buildRequest();
    if (request) void enqueue(request);
  };

  const canSubmit =
    source.trim().length > 0 &&
    !sourceError &&
    (full || (validation.validRanges.length === rows.length && rows.length > 0));

  const plan = planResult as Record<string, unknown> | null;
  const requestedDuration = plan?.nominal_duration_us as number | null | undefined;
  const uniqueDuration = plan?.unique_transfer_duration_us as number | null | undefined;
  const estimated = plan?.estimated_bytes;

  return (
    <div className="flex h-full min-h-0 w-full flex-col gap-2.5">
      <section
        aria-label="Source"
        className="shrink-0 rounded-3xl bg-card px-4 py-3 text-card-foreground shadow-sm ring-1 ring-foreground/10"
      >
        <div className="grid grid-cols-[minmax(0,3fr)_minmax(0,2fr)] items-start gap-3">
          <div className="min-w-0">
            <div className="grid grid-cols-[minmax(0,1fr)_8.5rem_auto] items-end gap-2.5">
              <Field
                label="Source"
                tip="Public Kick VOD page link, for example https://kick.com/channel/videos/id. Private and subscriber-only VODs are not supported."
              >
                <input
                  className={inputClass}
                  value={source}
                  onChange={(e) => setSource(e.target.value)}
                  placeholder="https://kick.com/channel/videos/id"
                />
              </Field>
              <Field label="Quality" tip={QUALITY_TIP} align="right">
                <NativeSelect value={quality} onChange={(e) => setQuality(e.target.value)}>
                  {qualityOptions.map((option) => (
                    <option key={option} value={option}>
                      {option}
                    </option>
                  ))}
                </NativeSelect>
              </Field>
              <div className="flex items-end">
                <Button
                  onClick={onInspect}
                  disabled={inspectBusy || !source.trim() || Boolean(sourceError)}
                  title="Load the VOD title, channel and duration without downloading video."
                >
                  <Search aria-hidden="true" />
                  {inspectBusy ? 'Inspecting…' : 'Inspect'}
                </Button>
              </div>
            </div>
            {sourceError ? (
              <Notice className="mt-2.5" tone="amber">
                <p role="alert">{sourceError}</p>
              </Notice>
            ) : null}
            {inspectError ? (
              <div className="mt-2.5">
                <ErrorBox error={inspectError} />
              </div>
            ) : null}
          </div>

          <div className="min-w-0">
            {inspectResult ? (
              <div className="rounded-2xl bg-muted/35 px-3.5 py-2 text-xs leading-relaxed text-foreground ring-1 ring-inset ring-border/60">
                <div className="grid grid-cols-2 gap-x-3 gap-y-0.5">
                  {typeof (inspectResult as Record<string, unknown>).channel === 'string' ? (
                    <div className="min-w-0">
                      <span className="text-muted-foreground">Channel: </span>
                      <span className="font-medium text-foreground break-words">
                        {String((inspectResult as Record<string, unknown>).channel)}
                      </span>
                    </div>
                  ) : null}
                  {typeof (inspectResult as Record<string, unknown>).title === 'string' ? (
                    <div className="min-w-0">
                      <span className="text-muted-foreground">Title: </span>
                      <span
                        className="line-clamp-2 font-medium text-foreground break-words"
                        title={String((inspectResult as Record<string, unknown>).title)}
                      >
                        {String((inspectResult as Record<string, unknown>).title)}
                      </span>
                    </div>
                  ) : null}
                </div>
                {typeof (inspectResult as Record<string, unknown>).recovery === 'string' ? (
                  <div className="mt-1.5 text-amber-300">
                    {String((inspectResult as Record<string, unknown>).recovery)}
                  </div>
                ) : null}
              </div>
            ) : null}
          </div>
        </div>
      </section>

      <div className="grid min-h-0 min-w-0 flex-1 grid-cols-[minmax(0,7fr)_minmax(16rem,3fr)] gap-3">
        <section
          aria-label="Preview and timeline"
          className="flex min-h-0 min-w-0 flex-col overflow-hidden rounded-3xl bg-card px-4 py-3 text-card-foreground shadow-sm ring-1 ring-foreground/10"
        >
          <div className="flex min-h-0 flex-1 flex-col gap-3">
            <section aria-label="Preview window" className="flex min-h-0 flex-1 flex-col">
              {previewUrl ? (
                <PreviewPlayer
                  key={previewUrl}
                  playlistUrl={previewUrl}
                  seekRequest={previewSeek}
                  qualities={variantHeights}
                />
              ) : (
                <PreviewPlaceholder />
              )}
            </section>

            <section aria-label="Ranges timeline" className="shrink-0 border-t border-border/60 pt-2">
              <div className="mb-1 flex items-center gap-1.5">
                <h3 className="text-sm font-medium text-foreground">Ranges timeline</h3>
                <InfoTip
                  label="Ranges timeline"
                  text="Drag handles or use arrow keys (Shift = 10 s). Times use whole seconds; overlapping ranges have an amber outline."
                />
              </div>
              {full ? (
                <div className="h-8 rounded-2xl bg-muted/25 ring-1 ring-inset ring-border/50" />
              ) : durationUs ? (
                <RangeTimeline
                  rows={rows}
                  validation={validation}
                  durationUs={durationUs}
                  disabled={planBusy || inspectBusy}
                  onChange={setRows}
                  onSeek={handleRangeSeek}
                />
              ) : (
                <div className="h-8 rounded-2xl border border-dashed border-border/80 bg-muted/15" />
              )}
            </section>
          </div>
        </section>

        <Panel
          title="Ranges selected"
          tip="Times use HH:MM:SS in whole seconds. Overlapping ranges are allowed and shared parts download once."
          className="flex min-h-0 min-w-0 flex-col overflow-hidden"
          bodyClassName="flex min-h-0 flex-1 flex-col px-4 pt-1.5 pb-3"
        >
          <RangeList
            rows={rows}
            validation={validation}
            disabled={planBusy || inspectBusy}
            full={full}
            onFullChange={setFull}
            onChange={setRows}
            onSeek={handleRangeSeek}
          />
        </Panel>
      </div>

      <section
        aria-label="Export controls"
        className="shrink-0 rounded-3xl bg-card px-4 py-3 text-card-foreground shadow-sm ring-1 ring-foreground/10 [&_input]:text-xs [&_label]:text-xs [&_select]:text-xs"
      >
        <div className="grid grid-cols-[minmax(0,0.85fr)_minmax(0,0.8fr)_minmax(0,1fr)_minmax(0,1.15fr)_minmax(0,1.25fr)_auto] items-start gap-2">
          <Field label="Output" tip={OUTPUT_TIP}>
            <NativeSelect value={output} onChange={(e) => setOutput(e.target.value as typeof output)}>
              <option value="separate">Separate MP4 files</option>
              <option value="merged">One merged MP4</option>
            </NativeSelect>
          </Field>
          <Field label="Trim mode" tip={MODE_TIP}>
            <NativeSelect value={mode} onChange={(e) => setMode(e.target.value as typeof mode)}>
              <option value="accurate">accurate</option>
              <option value="fast">fast</option>
            </NativeSelect>
          </Field>
          <Field label="Encoder" tip={ENCODER_TIP}>
            <NativeSelect
              value={encoder}
              disabled={mode === 'fast'}
              onChange={(e) => setEncoder(e.target.value as typeof encoder)}
            >
              <option value="auto">Auto (NVENC, then CPU)</option>
              <option value="cpu">CPU (libx264)</option>
              <option value="nvenc">NVENC</option>
            </NativeSelect>
          </Field>
          <Field
            label="Destination folder"
            tip="Folder for exported MP4 files and job data. Existing files are never overwritten."
          >
            <input className={inputClass} value={dest} onChange={(e) => setDest(e.target.value)} />
          </Field>
          <Field
            label="Output name"
            tip="Optional prefix for exported files. Leave empty to use the default name."
          >
            <input
              className={inputClass}
              value={name}
              onChange={(e) => setName(e.target.value)}
              placeholder="clip"
            />
          </Field>
          <div className="flex flex-wrap items-start justify-end gap-2 pt-5">
            <Button
              variant="secondary"
              onClick={onPlan}
              disabled={planBusy || !canSubmit}
              title="Check the download size and request count without downloading video."
            >
              <Play aria-hidden="true" />
              {planBusy ? 'Planning…' : 'Plan (no download)'}
            </Button>
            <Button
              onClick={onDownload}
              disabled={planBusy || !canSubmit}
              title="Download the selected ranges and save MP4 files."
            >
              <Download aria-hidden="true" />
              Download
            </Button>
          </div>
        </div>

        {planError || plan ? (
          <div className="mt-2.5 max-h-40 space-y-2 overflow-y-auto pr-1">
            <ErrorBox error={planError} />
            {plan ? (
              <div className="rounded-2xl bg-muted/40 p-3 text-sm ring-1 ring-inset ring-border/60">
                <div className="grid gap-x-4 gap-y-2 md:grid-cols-2">
                  <div title="Total length of the ranges you requested.">
                    <span className="text-muted-foreground">Requested duration: </span>
                    <span className="font-medium text-foreground">
                      {typeof requestedDuration === 'number'
                        ? formatDuration(requestedDuration / 1_000_000)
                        : 'unknown'}
                    </span>
                  </div>
                  <div title="Total media to download. Overlapping parts are downloaded once.">
                    <span className="text-muted-foreground">Transfer duration: </span>
                    <span className="font-medium text-foreground">
                      {typeof uniqueDuration === 'number'
                        ? formatDuration(uniqueDuration / 1_000_000)
                        : 'unknown'}
                    </span>
                  </div>
                  <div title="Number of separate media pieces to download.">
                    <span className="text-muted-foreground">Download pieces: </span>
                    <span className="font-medium text-foreground">{String(plan.resource_count ?? 'unknown')}</span>
                  </div>
                  <div title="Approximate download size.">
                    <span className="text-muted-foreground">Estimated size: </span>
                    <span className="font-medium text-foreground">
                      {typeof estimated === 'number' ? formatBytes(estimated) : 'unknown'}
                    </span>
                  </div>
                </div>
                {Array.isArray(plan.warnings) && plan.warnings.length > 0 ? (
                  <Notice className="mt-2.5" tone="amber">
                    <ul className="list-disc space-y-1 pl-4">
                      {(plan.warnings as string[]).map((w, i) => (
                        <li key={i}>{w}</li>
                      ))}
                    </ul>
                  </Notice>
                ) : null}
                <details className="mt-2.5">
                  <summary className="w-fit cursor-pointer text-xs font-medium text-muted-foreground transition-colors hover:text-foreground">
                    Show JSON details
                  </summary>
                  <div className="mt-2">
                    <JsonBlock value={plan} />
                  </div>
                </details>
              </div>
            ) : null}
          </div>
        ) : null}
      </section>
    </div>
  );
}
