import { describe, expect, test } from 'bun:test';
import {
  clampSeekSeconds,
  pickPreviewLevel,
  previewPlaylistUrl,
  previewSeekSeconds,
  previewVariantHeights,
  type PreviewLevelInfo,
} from './preview';

const levels: PreviewLevelInfo[] = [
  { index: 0, height: 1080, bitrate: 9_000_000 },
  { index: 1, height: 720, bitrate: 3_300_000 },
  { index: 2, height: 480, bitrate: 1_300_000 },
  { index: 3, height: 360, bitrate: 630_000 },
];

describe('previewPlaylistUrl', () => {
  test('reads the playlist URL from an HLS or Kick VOD inspect result', () => {
    expect(
      previewPlaylistUrl({
        source_type: 'hls_playlist',
        source: 'http://127.0.0.1:8787/vod.m3u8',
      }),
    ).toBe('http://127.0.0.1:8787/vod.m3u8');
    expect(
      previewPlaylistUrl({
        source_type: 'kick_vod',
        media_type: 'hls_playlist',
        source: 'https://stream.kick.com/example/master.m3u8',
      }),
    ).toBe('https://stream.kick.com/example/master.m3u8');
  });

  test('rejects results that are not playable HLS playlists', () => {
    expect(previewPlaylistUrl(null)).toBeNull();
    expect(previewPlaylistUrl({ source_type: 'direct_mp4', source: 'https://cdn.example/clip.mp4' })).toBeNull();
    expect(previewPlaylistUrl({ source_type: 'local_file', source: 'file:///tmp/clip.mp4' })).toBeNull();
    expect(
      previewPlaylistUrl({ source_type: 'kick_vod', media_type: 'direct_mp4', source: 'https://x.test/a.m3u8' }),
    ).toBeNull();
    expect(previewPlaylistUrl({ source_type: 'hls_playlist', source: 'not a url' })).toBeNull();
  });
});

describe('previewVariantHeights', () => {
  test('reads unique video heights from inspect variants, tallest first', () => {
    expect(
      previewVariantHeights({
        variants: [
          { resolution: [1280, 720], bandwidth: 3_000_000 },
          { resolution: [1920, 1080], bandwidth: 8_000_000 },
          { resolution: [1280, 720], bandwidth: 4_000_000 },
          { resolution: [640, 360], bandwidth: 800_000 },
        ],
      }),
    ).toEqual([1080, 720, 360]);
  });

  test('ignores missing and invalid variants', () => {
    expect(previewVariantHeights(null)).toEqual([]);
    expect(previewVariantHeights({ source_type: 'hls_playlist' })).toEqual([]);
    expect(
      previewVariantHeights({
        variants: [
          { resolution: null },
          { resolution: [0, 0] },
          { resolution: [640] },
          'bad',
          { resolution: [854, 480] },
        ],
      }),
    ).toEqual([480]);
  });
});

describe('preview sync helpers', () => {
  test('converts a range start or end timestamp to preview seconds', () => {
    expect(previewSeekSeconds('00:00:30')).toBe(30);
    expect(previewSeekSeconds('01:02:03')).toBe(3723);
    expect(previewSeekSeconds('00:00')).toBeNull();
    expect(previewSeekSeconds('00:60:00')).toBeNull();
    expect(previewSeekSeconds('')).toBeNull();
  });

  test('clamps preview seek targets to the media duration', () => {
    expect(clampSeekSeconds(30, 100)).toBe(30);
    expect(clampSeekSeconds(130, 100)).toBe(100);
    expect(clampSeekSeconds(-5, 100)).toBe(0);
    expect(clampSeekSeconds(30, Number.NaN)).toBe(30);
    expect(clampSeekSeconds(30, 0)).toBe(30);
  });
});

describe('pickPreviewLevel', () => {
  test('picks the exact 1080p and 720p levels', () => {
    expect(pickPreviewLevel(levels, 1080)?.index).toBe(0);
    expect(pickPreviewLevel(levels, 720)?.index).toBe(1);
  });

  test('falls back to the best available level when the request is missing', () => {
    const only360: PreviewLevelInfo[] = [{ index: 0, height: 360, bitrate: 1_200_000 }];
    expect(pickPreviewLevel(only360, 1080)?.height).toBe(360);
    expect(pickPreviewLevel(only360, 720)?.height).toBe(360);
    const only720: PreviewLevelInfo[] = [{ index: 0, height: 720, bitrate: 3_000_000 }];
    expect(pickPreviewLevel(only720, 1080)?.height).toBe(720);
    const only1080: PreviewLevelInfo[] = [{ index: 0, height: 1080, bitrate: 8_000_000 }];
    expect(pickPreviewLevel(only1080, 720)?.height).toBe(1080);
  });

  test('picks the higher bitrate when two levels share a height', () => {
    const duplicate: PreviewLevelInfo[] = [
      { index: 0, height: 720, bitrate: 2_000_000 },
      { index: 1, height: 720, bitrate: 3_500_000 },
    ];
    expect(pickPreviewLevel(duplicate, 720)?.index).toBe(1);
  });

  test('handles empty and unmeasured level lists', () => {
    expect(pickPreviewLevel([], 720)).toBeNull();
    expect(pickPreviewLevel([{ index: 0, height: 0, bitrate: 0 }], 720)?.index).toBe(0);
  });
});
