import { useRef } from 'react';
import { ArrowDown, ArrowRight, ArrowUp, Plus, X } from 'lucide-react';
import type { RangeInput } from '../types';
import {
  formatTimestamp,
  nextRangeId,
  parseTimestamp,
  randomRangeColor,
  type RangeValidation,
} from '../lib/ranges';
import { formatDuration } from '../lib/progress';
import { cn } from '../lib/utils';
import { Button, CheckboxRow, Notice, inputClass } from './ui';

interface RangeTimelineProps {
  rows: RangeInput[];
  validation: RangeValidation;
  durationUs: number | null;
  disabled?: boolean;
  onChange: (rows: RangeInput[]) => void;
  onSeek?: (time: string) => void;
}

interface RangeListProps {
  rows: RangeInput[];
  validation: RangeValidation;
  disabled?: boolean;
  full: boolean;
  onFullChange: (full: boolean) => void;
  onChange: (rows: RangeInput[]) => void;
  onSeek?: (time: string) => void;
}

function adjustTime(raw: string, deltaUs: number): string {
  const parsed = parseTimestamp(raw);
  if (parsed === null) return raw;
  return formatTimestamp(Math.max(0, parsed + deltaUs));
}

function rangeColor(row: RangeInput): string {
  return row.color ?? '#53FC18';
}

function overlapSet(validation: RangeValidation): Set<number> {
  const overlapRows = new Set<number>();
  for (const [a, b] of validation.overlaps) {
    overlapRows.add(a);
    overlapRows.add(b);
  }
  return overlapRows;
}

export function RangeTimeline({
  rows,
  validation,
  durationUs,
  disabled,
  onChange,
  onSeek,
}: RangeTimelineProps) {
  const timelineRef = useRef<HTMLDivElement | null>(null);

  const update = (index: number, patch: Partial<RangeInput>, notifySeek = true) => {
    onChange(rows.map((row, i) => (i === index ? { ...row, ...patch } : row)));
    if (!notifySeek) return;
    if (patch.start !== undefined) onSeek?.(patch.start);
    else if (patch.end !== undefined) onSeek?.(patch.end);
  };

  const startDrag = (index: number, edge: 'start' | 'end', event: React.PointerEvent<HTMLDivElement>) => {
    if (!durationUs || !timelineRef.current) return;
    event.preventDefault();
    const row = rows[index];
    // A simple click on a handle jumps the preview to that handle time.
    onSeek?.(edge === 'start' ? row.start : row.end);
    const element = timelineRef.current;
    const rect = element.getBoundingClientRect();
    let latestTime: string | null = null;
    const handleMove = (ev: PointerEvent) => {
      const ratio = Math.min(1, Math.max(0, (ev.clientX - rect.left) / rect.width));
      // Range selection uses whole seconds only.
      const us = Math.round((ratio * durationUs) / 1_000_000) * 1_000_000;
      const startUs = parseTimestamp(row.start);
      const endUs = parseTimestamp(row.end);
      if (edge === 'start') {
        const max = endUs !== null ? endUs - 1_000_000 : durationUs;
        const nextStart = formatTimestamp(Math.min(Math.max(0, us), Math.max(0, max)));
        latestTime = nextStart;
        update(index, { start: nextStart }, false);
      } else {
        const min = startUs !== null ? startUs + 1_000_000 : 0;
        const limit = Math.floor(durationUs / 1_000_000) * 1_000_000;
        const nextEnd = formatTimestamp(Math.max(Math.min(limit, us), Math.min(limit, min)));
        latestTime = nextEnd;
        update(index, { end: nextEnd }, false);
      }
    };
    const handleUp = () => {
      window.removeEventListener('pointermove', handleMove);
      window.removeEventListener('pointerup', handleUp);
      window.removeEventListener('pointercancel', handleUp);
      window.removeEventListener('blur', handleUp);
      if (latestTime !== null) onSeek?.(latestTime);
    };
    window.addEventListener('pointermove', handleMove);
    window.addEventListener('pointerup', handleUp);
    window.addEventListener('pointercancel', handleUp);
    window.addEventListener('blur', handleUp);
  };

  const overlapRows = overlapSet(validation);
  const ticks =
    durationUs && durationUs > 0
      ? [0, 0.25, 0.5, 0.75, 1].map((ratio) => ({
          ratio,
          label: formatTimestamp(Math.round(ratio * durationUs)),
        }))
      : [];

  const handleTitle = (row: RangeInput, index: number, edge: 'start' | 'end') =>
    `${row.id || index + 1} ${edge}: ${edge === 'start' ? row.start : row.end}. Drag or use arrow keys (Shift = 10 s).`;

  return (
    <div className="space-y-1">
      <div className="relative h-3 font-mono text-[0.625rem] leading-none text-muted-foreground" aria-hidden="true">
        {ticks.map((tick, index) => (
          <span
            key={index}
            className={cn(
              'absolute top-0',
              index === 0 ? 'left-0' : index === ticks.length - 1 ? 'right-0' : '-translate-x-1/2',
            )}
            style={
              index > 0 && index < ticks.length - 1 ? { left: `${tick.ratio * 100}%` } : undefined
            }
          >
            {tick.label}
          </span>
        ))}
      </div>

      <div
        ref={timelineRef}
        className="timeline-track relative h-8 rounded-2xl bg-muted/35 ring-1 ring-inset ring-border/60"
        title="Drag a handle to change when a range starts or ends."
      >
        {rows.map((row, index) => {
          const parsed = validation.rows[index];
          if (!parsed || parsed.startUs === null || parsed.endUs === null || !durationUs || durationUs <= 0) {
            return null;
          }
          const left = (parsed.startUs / durationUs) * 100;
          const width = Math.max(0.5, ((parsed.endUs - parsed.startUs) / durationUs) * 100);
          const color = rangeColor(row);
          const overlaps = overlapRows.has(index);
          return (
            <div
              key={index}
              className="absolute top-1 bottom-1 rounded-xl border-2"
              style={{
                left: `${left}%`,
                width: `${Math.min(width, 100 - left)}%`,
                backgroundColor: `color-mix(in srgb, ${color} 28%, transparent)`,
                borderColor: color,
                boxShadow: overlaps ? '0 0 0 1px rgba(251, 191, 36, 0.85)' : undefined,
              }}
              title={`${row.id || index + 1}: ${row.start} – ${row.end}`}
            >
              <span className="pointer-events-none absolute top-1/2 left-2.5 -translate-y-1/2 text-[0.625rem] leading-none font-semibold text-foreground/90">
                {row.id}
              </span>
              {!disabled ? (
                <>
                  <div
                    role="slider"
                    aria-label={`${row.id} start handle`}
                    aria-valuetext={row.start}
                    tabIndex={0}
                    title={handleTitle(row, index, 'start')}
                    className="absolute top-0 bottom-0 -left-[0.3125rem] w-2.5 cursor-ew-resize rounded-full shadow-sm outline-none focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-white"
                    style={{ backgroundColor: color }}
                    onPointerDown={(e) => startDrag(index, 'start', e)}
                    onKeyDown={(e) => {
                      if (e.key === 'ArrowLeft' || e.key === 'ArrowRight') {
                        e.preventDefault();
                        const step = (e.shiftKey ? 10 : 1) * 1_000_000;
                        update(index, {
                          start: adjustTime(row.start, e.key === 'ArrowLeft' ? -step : step),
                        });
                      }
                    }}
                  />
                  <div
                    role="slider"
                    aria-label={`${row.id} end handle`}
                    aria-valuetext={row.end}
                    tabIndex={0}
                    title={handleTitle(row, index, 'end')}
                    className="absolute top-0 bottom-0 -right-[0.3125rem] w-2.5 cursor-ew-resize rounded-full shadow-sm outline-none focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-white"
                    style={{ backgroundColor: color }}
                    onPointerDown={(e) => startDrag(index, 'end', e)}
                    onKeyDown={(e) => {
                      if (e.key === 'ArrowLeft' || e.key === 'ArrowRight') {
                        e.preventDefault();
                        const step = (e.shiftKey ? 10 : 1) * 1_000_000;
                        update(index, {
                          end: adjustTime(row.end, e.key === 'ArrowLeft' ? -step : step),
                        });
                      }
                    }}
                  />
                </>
              ) : null}
            </div>
          );
        })}
      </div>
    </div>
  );
}

export function RangeList({
  rows,
  validation,
  disabled,
  full,
  onFullChange,
  onChange,
  onSeek,
}: RangeListProps) {
  const update = (index: number, patch: Partial<RangeInput>, notifySeek = true) => {
    onChange(rows.map((row, i) => (i === index ? { ...row, ...patch } : row)));
    if (!notifySeek) return;
    if (patch.start !== undefined) onSeek?.(patch.start);
    else if (patch.end !== undefined) onSeek?.(patch.end);
  };

  const move = (index: number, delta: number) => {
    const target = index + delta;
    if (target < 0 || target >= rows.length) return;
    const next = [...rows];
    [next[index], next[target]] = [next[target], next[index]];
    onChange(next);
  };

  const overlapRows = overlapSet(validation);
  const totalLabel =
    validation.nominalUs !== null ? formatTimestamp(validation.nominalUs) : '--:--:--';
  const rangeCount = rows.length;

  return (
    <div className="flex min-h-0 flex-1 flex-col gap-2.5">
      <div className="flex shrink-0 items-center justify-between gap-2 rounded-2xl bg-muted/35 px-3 py-2 ring-1 ring-inset ring-border/55">
        <CheckboxRow
          checked={full}
          onChange={onFullChange}
          label="Full VOD"
          tip="Download the whole video instead of the selected ranges."
        />
        <Button
          variant="secondary"
          size="sm"
          aria-label="Add range"
          title={
            full
              ? 'Uncheck Full VOD to add a range.'
              : 'Add a range from 00:00:00 to 00:01:00.'
          }
          disabled={disabled || full}
          onClick={() =>
            onChange([
              ...rows,
              {
                id: nextRangeId(rows),
                start: '00:00:00',
                end: '00:01:00',
                color: randomRangeColor(rows.map((row) => row.color)),
              },
            ])
          }
        >
          <Plus aria-hidden="true" />
          Range
        </Button>
      </div>

      {full ? (
        <div className="min-h-0 flex-1" />
      ) : (
        <>
          {rows.length > 0 ? (
            <div className="min-h-0 flex-1 space-y-2 overflow-y-auto pr-1">
              {rows.map((row, index) => {
              const parsed = validation.rows[index];
              const durationLabel =
                parsed && parsed.durationUs !== null
                  ? formatDuration(parsed.durationUs / 1_000_000)
                  : '—';
              return (
                <div
                  key={index}
                  className={cn(
                    'rounded-2xl p-2 ring-1 ring-inset',
                    overlapRows.has(index)
                      ? 'bg-amber-400/[0.06] ring-amber-400/25'
                      : 'bg-muted/35 ring-border/55',
                  )}
                >
                  <div className="flex items-center justify-between gap-2">
                    <div className="flex min-w-0 items-center gap-1.5">
                      <span
                        aria-hidden="true"
                        title="Timeline color"
                        className="size-2.5 shrink-0 rounded-full ring-1 ring-foreground/25"
                        style={{ backgroundColor: rangeColor(row) }}
                      />
                      <span className="flex items-center gap-0.5 text-xs text-muted-foreground">
                        [
                        <input
                          aria-label={`Range ${index + 1} label`}
                          title="Name used in the file name, for example A creates export-A.mp4."
                          className="h-6 w-8 rounded-lg bg-input/50 px-1 text-center text-xs font-semibold text-foreground outline-none transition-shadow focus-visible:bg-input/70 focus-visible:ring-[3px] focus-visible:ring-ring/30 disabled:cursor-not-allowed disabled:opacity-50"
                          value={row.id}
                          disabled={disabled}
                          onChange={(e) => update(index, { id: e.target.value })}
                        />
                        ]
                      </span>
                      <span
                        className="rounded-lg bg-background/45 px-1.5 py-0.5 text-[0.625rem] font-medium text-muted-foreground ring-1 ring-inset ring-border/60"
                        title="Range length"
                      >
                        {durationLabel}
                      </span>
                    </div>
                    <div className="flex items-center gap-0.5">
                      <Button
                        variant="ghost"
                        size="icon-sm"
                        className="size-6 rounded-lg"
                        aria-label="Move earlier in the export order"
                        disabled={disabled || index === 0}
                        onClick={() => move(index, -1)}
                        title="Move earlier in the export order."
                      >
                        <ArrowUp aria-hidden="true" />
                      </Button>
                      <Button
                        variant="ghost"
                        size="icon-sm"
                        className="size-6 rounded-lg"
                        aria-label="Move later in the export order"
                        disabled={disabled || index === rows.length - 1}
                        onClick={() => move(index, 1)}
                        title="Move later in the export order."
                      >
                        <ArrowDown aria-hidden="true" />
                      </Button>
                      <Button
                        variant="ghost"
                        size="icon-sm"
                        className="size-6 rounded-lg hover:bg-destructive/10 hover:text-destructive"
                        aria-label="Remove this range"
                        disabled={disabled}
                        onClick={() => onChange(rows.filter((_, i) => i !== index))}
                        title="Remove this range."
                      >
                        <X aria-hidden="true" />
                      </Button>
                    </div>
                  </div>

                  <div className="mt-1.5 flex items-center gap-1.5">
                    <input
                      aria-label={`Range ${row.id || index + 1} start`}
                      title="Start time (HH:MM:SS). Arrow keys step by 1 second; hold Shift for 10 seconds."
                      className={cn(inputClass, 'h-7 min-w-0 flex-1 px-2 font-mono text-xs')}
                      value={row.start}
                      placeholder="HH:MM:SS"
                      disabled={disabled}
                      onChange={(e) => update(index, { start: e.target.value })}
                      onBlur={(e) => update(index, { start: e.target.value.trim() })}
                      onKeyDown={(e) => {
                        if (e.key === 'ArrowUp' || e.key === 'ArrowDown') {
                          e.preventDefault();
                          const step = (e.shiftKey ? 10 : 1) * 1_000_000;
                          update(index, {
                            start: adjustTime(row.start, e.key === 'ArrowUp' ? step : -step),
                          });
                        }
                      }}
                    />
                    <ArrowRight aria-hidden="true" className="size-3.5 shrink-0 text-muted-foreground" />
                    <input
                      aria-label={`Range ${row.id || index + 1} end`}
                      title="End time (HH:MM:SS), not included. Arrow keys step by 1 second; hold Shift for 10 seconds."
                      className={cn(inputClass, 'h-7 min-w-0 flex-1 px-2 font-mono text-xs')}
                      value={row.end}
                      placeholder="HH:MM:SS"
                      disabled={disabled}
                      onChange={(e) => update(index, { end: e.target.value })}
                      onBlur={(e) => update(index, { end: e.target.value.trim() })}
                      onKeyDown={(e) => {
                        if (e.key === 'ArrowUp' || e.key === 'ArrowDown') {
                          e.preventDefault();
                          const step = (e.shiftKey ? 10 : 1) * 1_000_000;
                          update(index, {
                            end: adjustTime(row.end, e.key === 'ArrowUp' ? step : -step),
                          });
                        }
                      }}
                    />
                  </div>
                </div>
              );
              })}
            </div>
          ) : null}

          {rows.length === 0 ? <div className="min-h-0 flex-1" /> : null}
        </>
      )}

      {!full && validation.errors.length > 0 ? (
        <Notice tone="red">
          <ul className="list-disc space-y-1 pl-4">
            {validation.errors.map((error, i) => (
              <li key={i}>{error}</li>
            ))}
          </ul>
        </Notice>
      ) : null}
      {!full && validation.overlaps.length > 0 ? (
        <Notice tone="amber">
          <p>Ranges overlap. Shared content is downloaded once and saved in each range.</p>
        </Notice>
      ) : null}

      <div className="shrink-0 border-t border-border/60 pt-2.5 text-xs text-muted-foreground">
        {full ? (
          <span>Full source selected</span>
        ) : (
          <div className="flex flex-wrap items-center justify-between gap-x-2 gap-y-1">
            <span>
              {rangeCount} range{rangeCount === 1 ? '' : 's'} selected
            </span>
            <span>
              Total:{' '}
              <span className="font-mono text-foreground">{totalLabel}</span>
            </span>
          </div>
        )}
      </div>
    </div>
  );
}
