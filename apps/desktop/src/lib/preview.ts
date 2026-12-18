import { parseTimestamp } from './ranges';

export interface PreviewLevelInfo {
  index: number;
  height: number;
  bitrate: number;
}

export interface PreviewSeekRequest {
  seconds: number;
  token: number;
}

/** Read the playable m3u8 URL from an inspect result. */
export function previewPlaylistUrl(result: unknown): string | null {
  if (!result || typeof result !== 'object') return null;
  const data = result as Record<string, unknown>;
  const sourceType = typeof data.source_type === 'string' ? data.source_type : '';
  if (sourceType !== 'hls_playlist' && sourceType !== 'kick_vod') return null;
  if (sourceType === 'kick_vod' && data.media_type !== 'hls_playlist') return null;
  const raw = data.source;
  if (typeof raw !== 'string' || raw.trim().length === 0) return null;
  try {
    const parsed = new URL(raw);
    if (parsed.protocol !== 'http:' && parsed.protocol !== 'https:') return null;
    if (!parsed.pathname.toLowerCase().endsWith('.m3u8')) return null;
    return raw;
  } catch {
    return null;
  }
}

/** Read unique video heights from inspect result variants, tallest first. */
export function previewVariantHeights(result: unknown): number[] {
  if (!result || typeof result !== 'object') return [];
  const variants = (result as Record<string, unknown>).variants;
  if (!Array.isArray(variants)) return [];
  const heights = new Set<number>();
  for (const variant of variants) {
    if (!variant || typeof variant !== 'object') continue;
    const resolution = (variant as Record<string, unknown>).resolution;
    if (!Array.isArray(resolution)) continue;
    const height = Number(resolution[1]);
    if (Number.isFinite(height) && height > 0) heights.add(Math.round(height));
  }
  return [...heights].sort((a, b) => b - a);
}

/** Convert a range start or end timestamp to seconds for the preview player. */
export function previewSeekSeconds(raw: string): number | null {
  const us = parseTimestamp(raw);
  return us === null ? null : us / 1_000_000;
}

/** Keep a preview seek target inside the media duration. */
export function clampSeekSeconds(targetSeconds: number, durationSeconds: number): number {
  const target = Number.isFinite(targetSeconds) ? Math.max(0, targetSeconds) : 0;
  if (!Number.isFinite(durationSeconds) || durationSeconds <= 0) return target;
  return Math.min(target, durationSeconds);
}

/**
 * Choose a playlist level for the requested preview height.
 * Prefer an exact match, then the tallest level below it, then the shortest above it.
 */
export function pickPreviewLevel(
  levels: PreviewLevelInfo[],
  requestedHeight: number,
): PreviewLevelInfo | null {
  if (levels.length === 0) return null;
  const measured = levels.filter((level) => Number.isFinite(level.height) && level.height > 0);
  if (measured.length === 0) return levels[0];
  const highestBitrate = (list: PreviewLevelInfo[]) =>
    list.reduce((best, level) => (level.bitrate > best.bitrate ? level : best));
  const exact = measured.filter((level) => level.height === requestedHeight);
  if (exact.length > 0) return highestBitrate(exact);
  const below = measured.filter((level) => level.height < requestedHeight);
  if (below.length > 0) {
    const tallest = Math.max(...below.map((level) => level.height));
    return highestBitrate(below.filter((level) => level.height === tallest));
  }
  const above = measured.filter((level) => level.height > requestedHeight);
  if (above.length > 0) {
    const shortest = Math.min(...above.map((level) => level.height));
    return highestBitrate(above.filter((level) => level.height === shortest));
  }
  return levels[0];
}
