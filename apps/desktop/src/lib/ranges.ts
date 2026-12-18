import type { RangeInput } from '../types';

const TIME_RE = /^(\d+):(\d{1,2}):(\d{1,2})$/;

/** Parse HH:MM:SS (whole seconds) into microseconds. Hours may exceed 23. */
export function parseTimestamp(raw: string): number | null {
  const match = TIME_RE.exec(raw.trim());
  if (!match) return null;
  const hours = Number(match[1]);
  const minutes = Number(match[2]);
  const seconds = Number(match[3]);
  if (!Number.isSafeInteger(hours) || minutes > 59 || seconds > 59) return null;
  const totalSeconds = hours * 3600 + minutes * 60 + seconds;
  const totalUs = totalSeconds * 1_000_000;
  return Number.isSafeInteger(totalSeconds) && Number.isSafeInteger(totalUs) ? totalUs : null;
}

/** Format microseconds as HH:MM:SS (whole seconds, rounded down). */
export function formatTimestamp(us: number): string {
  if (!Number.isFinite(us) || us <= 0) return '00:00:00';
  const whole = Math.floor(us / 1_000_000);
  const h = Math.floor(whole / 3600);
  const m = Math.floor((whole % 3600) / 60);
  const s = whole % 60;
  return `${String(h).padStart(2, '0')}:${String(m).padStart(2, '0')}:${String(s).padStart(2, '0')}`;
}

type Rgb = [number, number, number];

function parseHex(value: string): Rgb | null {
  const match = /^#?([0-9a-f]{6})$/i.exec(value.trim());
  if (!match) return null;
  const hex = match[1];
  return [
    Number.parseInt(hex.slice(0, 2), 16),
    Number.parseInt(hex.slice(2, 4), 16),
    Number.parseInt(hex.slice(4, 6), 16),
  ];
}

function hslToHex(h: number, s: number, l: number): string {
  const c = (1 - Math.abs(2 * l - 1)) * s;
  const x = c * (1 - Math.abs(((h / 60) % 2) - 1));
  const m = l - c / 2;
  let r = 0;
  let g = 0;
  let b = 0;
  if (h < 60) [r, g, b] = [c, x, 0];
  else if (h < 120) [r, g, b] = [x, c, 0];
  else if (h < 180) [r, g, b] = [0, c, x];
  else if (h < 240) [r, g, b] = [0, x, c];
  else if (h < 300) [r, g, b] = [x, 0, c];
  else [r, g, b] = [c, 0, x];
  const channel = (value: number) =>
    Math.round((value + m) * 255)
      .toString(16)
      .padStart(2, '0');
  return `#${channel(r)}${channel(g)}${channel(b)}`.toUpperCase();
}

function luminance([r, g, b]: Rgb): number {
  const linear = (value: number) => {
    const channel = value / 255;
    return channel <= 0.04045 ? channel / 12.92 : ((channel + 0.055) / 1.055) ** 2.4;
  };
  return 0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b);
}

export function rangeColorContrast(value: string, background = '#141416'): number {
  const foreground = parseHex(value);
  const back = parseHex(background);
  if (!foreground || !back) return 1;
  const a = luminance(foreground);
  const b = luminance(back);
  const lighter = Math.max(a, b);
  const darker = Math.min(a, b);
  return (lighter + 0.05) / (darker + 0.05);
}

function rgbDistance(a: Rgb, b: Rgb): number {
  return Math.hypot(a[0] - b[0], a[1] - b[1], a[2] - b[2]);
}

/** Pick a random bright hex color that stays visible on the dark UI background. */
export function randomRangeColor(existing: Array<string | undefined> = []): string {
  const used = existing
    .map((value) => (value ? parseHex(value) : null))
    .filter((value): value is Rgb => value !== null);
  let candidate = '#53FC18';
  for (let attempt = 0; attempt < 120; attempt++) {
    const hue = Math.random() * 360;
    const saturation = 0.72 + Math.random() * 0.2;
    const lightness = 0.65 + Math.random() * 0.13;
    candidate = hslToHex(hue, saturation, lightness);
    if (rangeColorContrast(candidate) < 4.5) continue;
    const rgb = parseHex(candidate);
    if (!rgb) continue;
    if (used.length > 0 && used.some((color) => rgbDistance(color, rgb) < 65)) continue;
    return candidate;
  }
  return hslToHex((used.length * 137.508) % 360, 0.78, 0.78);
}

export function nextRangeId(rows: RangeInput[]): string {
  const used = new Set(rows.map((r) => r.id));
  for (let i = 0; i < 26; i++) {
    const id = String.fromCharCode(65 + i);
    if (!used.has(id)) return id;
  }
  let n = rows.length + 1;
  while (used.has(`R${n}`)) n++;
  return `R${n}`;
}

export interface ParsedRow {
  id: string;
  startUs: number | null;
  endUs: number | null;
  durationUs: number | null;
}

export interface RangeValidation {
  errors: string[];
  rows: ParsedRow[];
  /** Index pairs of rows whose time spans overlap. Overlaps are allowed. */
  overlaps: Array<[number, number]>;
  validRanges: RangeInput[];
  nominalUs: number | null;
}

export function validateRanges(rows: RangeInput[], durationUs?: number | null): RangeValidation {
  const errors: string[] = [];
  const counts = new Map<string, number>();
  rows.forEach((r) => counts.set(r.id.trim(), (counts.get(r.id.trim()) ?? 0) + 1));
  const limit = typeof durationUs === 'number' ? durationUs : null;

  const parsed: ParsedRow[] = rows.map((row, index) => {
    const id = row.id.trim();
    const label = id || `range ${index + 1}`;
    const startUs = parseTimestamp(row.start);
    const endUs = parseTimestamp(row.end);
    if (!id) errors.push(`Range ${index + 1}: enter a label.`);
    else if ((counts.get(id) ?? 0) > 1) errors.push(`Range ${label}: duplicate label.`);
    if (startUs === null) errors.push(`Range ${label}: start time must be HH:MM:SS.`);
    if (endUs === null) errors.push(`Range ${label}: end time must be HH:MM:SS.`);
    if (startUs !== null && endUs !== null && endUs <= startUs) {
      errors.push(`Range ${label}: end must be after start.`);
    }
    if (limit !== null && endUs !== null && endUs > limit) {
      errors.push(`Range ${label}: end is past the source duration (${formatTimestamp(limit)}).`);
    }
    const durationUs = startUs !== null && endUs !== null && endUs > startUs ? endUs - startUs : null;
    return { id, startUs, endUs, durationUs };
  });

  const overlaps: Array<[number, number]> = [];
  for (let i = 0; i < parsed.length; i++) {
    for (let j = i + 1; j < parsed.length; j++) {
      const a = parsed[i];
      const b = parsed[j];
      if (
        a.startUs !== null &&
        a.endUs !== null &&
        b.startUs !== null &&
        b.endUs !== null &&
        a.startUs < b.endUs &&
        b.startUs < a.endUs
      ) {
        overlaps.push([i, j]);
      }
    }
  }

  const validRanges = rows
    .filter((_, i) => {
      const r = parsed[i];
      if (!r.id || (counts.get(r.id) ?? 0) > 1 || r.durationUs === null) return false;
      if (limit !== null && r.endUs !== null && r.endUs > limit) return false;
      return true;
    })
    .map((row) => ({ id: row.id.trim(), start: row.start.trim(), end: row.end.trim() }));

  const nominalUs =
    rows.length === 0
      ? 0
      : validRanges.length === rows.length
        ? parsed.reduce((sum, r) => sum + (r.durationUs ?? 0), 0)
        : null;

  return { errors, rows: parsed, overlaps, validRanges, nominalUs };
}
