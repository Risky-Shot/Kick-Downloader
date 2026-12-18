# Kick VOD and clip downloader | Technical specification

## 1. Product contract

Build a Windows-first desktop app and reusable Rust CLI. A user selects a source, chooses quality, adds ordered time ranges and exports separate MP4 files or one combined video. The app must skip unrelated HLS media at the HTTP layer. Full downloads require an explicit choice. All processing runs locally.

The first acceptance case uses a four-hour VOD. Export 01:00:00–02:00:00 and 02:30:00–03:00:00 as two files of 60 and 30 minutes or one 90-minute file. The 30-minute gap must never appear in the output.

### Source capabilities

| Input | Required behavior |
|---|---|
| Channel slug or Kick channel URL | Look up channel metadata with the documented API when configured. Show available actions and explain unavailable capabilities. |
| Kick VOD page | Resolve a public VOD page to its HLS recording playlist and metadata, then inspect, plan and download selected ranges. Private and subscriber-only VODs are not supported. If Kick blocks a metadata request with HTTP 403, return a clear error and do not bypass the block. |
| Kick clip page | Identify the provider and media type. Clip resolution is not supported; offer the official page link and import options. |
| Authorized completed HLS playlist | Support direct media and master playlists, quality selection, full or multi-range download. |
| Authorized direct MP4 clip | Stream the whole file to disk on explicit download. Verify before publishing. |
| Local VOD or clip | Inspect, trim and merge locally. No network required. |

Remote MP4 partial downloads, live recording, DRM handling, smart rendering and cloud processing are outside v1. If a remote MP4 is supplied for a partial job, explain that local import is required. Never silently retrieve the entire file.

### Kick integration

Use `GET https://api.kick.com/public/v1/channels?slug={slug}` with an appropriate bearer token. Keep any client secret outside distributed binaries. A configurable credential broker can provide channel metadata for a distributed build. The CLI and local tools must work without it.

The official public API documents channel lookup. Public VOD page resolution uses the public Kick web player endpoints (`POST https://web.kick.com/api/v1/stream/{id}/playback` and `GET https://web.kick.com/api/v1/channels/{channel_id}/videos/{id}`) without login. These are not documented public API endpoints and can change; keep them isolated in the provider. Private and subscriber-only VODs are not supported. Channel archive enumeration, clip listing and clip resolution remain unsupported typed capability errors. Do not use scraped sessions or access-control workarounds.

Expose separate capabilities for lookup, VOD listing, clip listing and media resolution. Unsupported operations return a typed capability error. A real listing provider must return stable IDs, title, duration, publication time, optional thumbnail, availability and pagination when provided. Preserve opaque cursors, deduplicate by provider/type/ID and resolve media just before a job starts. A metadata token alone does not establish download rights.

Until official access exists, offer [Creator Dashboard VODs](https://dashboard.kick.com/studio/vods) for a creator’s own downloads and the native clip download action on Kick. Support importing those files. This fallback cannot save bandwidth on the initial dashboard download. Treat automated channel browsing and download as an outstanding integration until demonstrated end to end.

## 2. Implementation boundaries

| Workspace component | Owns |
|---|---|
| crates/core | Job types, time validation, lifecycle and typed errors |
| crates/providers | Channel lookup, source classification, capabilities and source refresh |
| crates/hls | Playlist parsing, rendition selection, timeline and pure range planner |
| crates/downloader | Tokio scheduler, reqwest streaming, retry, cancellation and cache |
| crates/media | Local manifest writer, FFmpeg export and FFprobe validation |
| crates/storage | SQLite migrations, checkpoints and recovery |
| apps/cli | Headless commands and JSON reports |
| apps/desktop | Tauri v2 commands, React, TypeScript, Vite, Tailwind, shadcn/ui and Zustand |

Use serde for contracts, a tested HLS parser such as m3u8-rs, rusqlite on a dedicated database worker, tracing for diagnostics and tokio-util for cancellation. Bundle FFmpeg and FFprobe as versioned sidecars for desktop. Verify redistribution obligations for the chosen builds. Keep Tauri dependencies out of the engine.

### CLI contract

Provide `inspect`, `plan`, `download`, `resume` and `cancel`. The following examples assume the test fixture described in S1 is running. Real signed sources should be supplied through redacted input rather than command history.

```sh
kickdl --fixture plan --source http://127.0.0.1:8787/vod.m3u8 --range 01:00:00-02:00:00 --range 02:30:00-03:00:00 --json
kickdl --fixture download --source http://127.0.0.1:8787/vod.m3u8 --range 01:00:00-02:00:00 --range 02:30:00-03:00:00 --output merged --mode accurate --dest ./exports
```

Allow loopback HTTP only in an explicit fixture configuration. The CLI uses `--fixture` (or `KICKDL_FIXTURE=1`) for loopback HTTP and `--fixture` with the source id `fixture-vod-4h` with `--fixture-base` for the local fixture provider. Plan mode fetches playlists only and reports nominal selections, required dependencies, estimated bytes when known, and any unresolved pre-roll. Print structured progress to stderr and final JSON to stdout. Fail with a nonzero exit status on incomplete jobs.

### Example engine request

```json
{
  "source_id": "fixture-vod-4h",
  "quality": "best",
  "full": false,
  "ranges": [
    {"id":"A","start_us":3600000000,"end_us":7200000000},
    {"id":"B","start_us":9000000000,"end_us":10800000000}
  ],
  "output": "merged",
  "mode": "accurate",
  "container": "mp4",
  "destination": "./exports"
}
```

Resolve source IDs via a backend registry. Exactly one of explicit full mode or a nonempty range list is valid. Default to separate files and fast trimming for range jobs. Offer fast mode with a visible boundary warning. Use stream copy for compatible full jobs.

## 3. Selective fetching algorithm

1. Parse HH:MM:SS[.ffffff] into checked microseconds. Allow hours above 23. Reject invalid fields, duplicate range IDs and any range violating 0 ≤ start < end ≤ available duration. End is exclusive.
2. Resolve the selected rendition and associated audio. Use actual EXTINF durations with decimal precision and cumulative rounding. Never infer offsets from target duration or a fixed segment size. Resolve relative URIs against the final playlist URL.
3. Model each segment with track, sequence, discontinuity epoch, start, end, URI, optional byte range and initialization reference. Index audio and video independently on their common presentation timeline. Do not pair them by ordinal.
4. For each range select segments where `segment.start < range.end && segment.end > range.start`. Keep a per-range ordered reference list. Take the union of required resources for transport only. Preserve repeated selections and overlaps in output.
5. Include required initialization sections and any decode dependencies. For independent segments aligned to cuts, fetch no predecessors. Otherwise inspect selected media locally and extend backwards only to a decodable start within the same epoch. Bound this search to three predecessor segments by default. Record each reason and fail clearly if unresolved. Never scan the entire prefix.
6. Cache by source version, rendition, track, epoch, sequence and byte range. Deduplicate shared initialization resources. For byte-range playlists require matching HTTP 206 and Content-Range. Abort on an ignored Range request before consuming a full object.
7. Construct one local playlist per range and track, in playlist order. Preserve relevant initialization and discontinuity tags. Rewrite all URIs to owned files. If a byte range was saved as its own file, remove the original remote byte offset.
8. Compute trim offsets from the local media’s measured presentation timestamps and the planned timeline. A range beginning at 3600 s with its first segment at 3598 s needs a 2 s local trim. Preserve relative audio timing. Reject unresolved gaps, incompatible transitions, encrypted sources and unfinished live playlists with a specific reason.

A six-second test segment N spans [(N−1)×6, N×6) seconds. In production the media sequence can start at any value.

## 4. Network, disk and recovery

- Start with two concurrent jobs, six segment workers per job, twelve global requests and one encoder. Use bounded queues and share the HTTP client. Limit concurrency per origin.
- Retry transient network errors and 5xx responses up to four times with exponential backoff and jitter. Respect Retry-After for 429. For 401/403 attempt one authorized renewal, then request new input. Stop on persistent missing media.
- Validate all resolved and redirected URLs. Restrict remote inputs to HTTPS and block private network destinations outside the test harness. Never forward provider credentials to unrelated origins. Keep signed URLs in memory. Use opaque source references and request reimport after restart when needed.
- Write each resource to a unique .part file, validate length or range and record a checksum, then atomically rename and checkpoint. Never infer completion from existence alone. Detect low space and preserve resumable work.
- SQLite tables cover jobs, ordered ranges, resources, range-resource mappings, outputs and settings. Store source identity, rendition, timeline fingerprint, state, byte count, checksum and relative paths. Uniquely constrain resources within a job. Derive history from terminal jobs.
- On pause stop dispatch, settle or discard partial transfers and checkpoint. On restart reconcile files with the database. Revalidate identity, quality, track layout, timings and sequence before reuse. Expiring query tokens alone may change. A changed recording requires a fresh plan with no stale joins.
- Lifecycle runs queued → resolving → planning → downloading → processing → validating → completed. Support paused, needs-input, failed and cancelled states. Cancellation stops workers and child processes. Restart interrupted encoding with cached media. Preserve successful outputs.
- Publish only after validation using a same-volume temporary output and no-clobber rename. Sanitize Windows filenames, reserved names and traversal. Remove owned temporary files only after success or explicit discard.

## 5. Export and interface

Fast mode copies compatible streams from a decodable boundary. Show actual effective bounds and warn if extra material is included. Accurate mode trims decoded audio and video with trim/atrim, normalizes timestamps while preserving sync, and uses a single concat filter graph for merged output. Encode once to H.264/AAC. Detect usable NVENC by trial encode and offer CPU fallback. Preserve source timing, including variable frame rates. Avoid concatenating raw segment bytes or independently padded AAC tracks.

Validate stream presence, duration, monotonic decode timestamps and playable start, joins and end. For accurate controlled fixtures allow one frame of video error and one encoded audio frame of audio error. Verify content at cuts using known frame markers. Keep logs and cache on failure.

Desktop screens include source entry, channel browser, range editor, queue, history and settings. Desktop range selection uses whole seconds in HH:MM:SS format; the shared CLI parser still accepts optional fractional seconds. Support keyboard timestamp editing, draggable handles, range labeling, reordering, deletion, quality and export controls. Show requested duration separately from unique transfer duration. Estimate bytes from average bitrate when known. Otherwise display unknown. Never start a remote preview or speculative media fetch during planning.

Tauri commands expose inspect, plan, enqueue, pause, resume, cancel, retry and list jobs. Send progress at most four times per second per job plus immediate state changes. Include job ID, revision, stage, verified resources, total resources, bytes, speed and optional ETA. Rehydrate snapshots after reload and ignore stale events. Show export progress separately from downloads.

## 6. Acceptance suite

| ID | Fixture or action | Required evidence |
|---|---|---|
| S1 | 2,400 independent six-second muxed segments named 1 through 2400, no initialization file, no retries, cold cache, example ranges | Plan makes zero media requests. Download makes exactly 900 media GETs for 601–1200 and 1501–1800. No other media method or URL is touched. Count playlists separately. |
| S2 | Same four hours with seven-second independent segments and a short final segment | 515 + 258 = 773 selected segments. Local starts 3598 and 8995 s. Trim 2 and 5 s respectively. |
| S3 | Six-second fixture, 01:00:04–01:00:16 | Fetch 601–603 only. Trim four seconds at the front and two at the end. Accurate result is 12 s. |
| S4 | 01:00–02:00 and 01:30–02:30 in hours and minutes | Fetch 900 unique six-second segments. Export 120 minutes including repeated content, with 90 minutes of source transfer. Reverse range order and check markers. |
| S5 | Kill process after 650 verified resources in S1 with no other completed transfers | Reuse 650 and fetch 250. Corrupt one verified file in a second run and fetch 251. |
| S6 | Accurate separate and merged exports | FFprobe reports 3600, 1800 and 5400 s within tolerance. Verify the merged join switches from just before 02:00:00 to 02:30:00. |
| S7 | Variable lengths, nonzero media sequence, fMP4, separate audio, discontinuity and byte ranges | Correct resource sets and sync. Reject invalid server range responses, missing media and irreconcilable timelines. |
| S8 | Direct MP4 clip, local file, inaccessible page, disabled listing and explicit full VOD | Verify each path, safe filenames and clear capability messaging. No unintended transfers. |
| S9 | Retry, token expiry, changed source, pause, disk full, cancellation and failed encoding | Bounded retries, no secrets, no stale reuse, no corrupt published output and no orphan processes. |
| S10 | Authorized channel integration when available | Demonstrate real paginated listings, clip download and partial VOD export. Record supported scopes and evidence separately from simulated results. |

## References

- [Kick API index](https://docs.kick.com/llms.txt) and [channel lookup](https://docs.kick.com/apis/channels)
- [Kick VOD download guide](https://help.kick.com/en/articles/7832538-how-to-download-your-kick-vod) and [clips guide](https://help.kick.com/en/articles/7120566-how-to-create-clips-on-kick)
- [Kick developer terms](https://dev.kick.com/terms-of-service) and [service terms](https://kick.com/terms-of-service)
- [HLS specification](https://www.rfc-editor.org/rfc/rfc8216.html), [FFmpeg filters](https://ffmpeg.org/ffmpeg-filters.html) and [Tauri sidecars](https://v2.tauri.app/develop/sidecar/)
