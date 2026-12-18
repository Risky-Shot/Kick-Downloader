# kickdl — selective VOD downloader

A Rust CLI and engine library for selective HLS VOD downloads. The engine plans
every range from checked HLS timelines, downloads only the planned media
resources with bounded concurrency, and exports playable MP4 files through
FFmpeg. All range math and scheduling are shared Rust code in the workspace
crates. A Tauri v2 desktop shell in `apps/desktop` calls the same engine through
the `kickdl` CLI.

## Workspace

| Path | Role |
|---|---|
| `crates/core` | Job request types, checked microsecond parsing, validation errors, lifecycle states, redaction |
| `crates/hls` | Master/media playlist parser, rendition selection, cumulative timelines, pure range planner, predecessor dependency records |
| `crates/providers` | Source classification, capability matrix, official Kick channel lookup, public Kick VOD page resolution, credential-free fixture provider, URL guard |
| `crates/downloader` | Tokio scheduler, reqwest streaming, retries/backoff, byte-range checks, cancellation, checksum-verified resume |
| `crates/storage` | SQLite migrations and dedicated database worker thread |
| `crates/media` | Local manifest writer, FFmpeg export (accurate/fast, separate/merged), FFprobe validation, safe publish |
| `crates/fixture` | Loopback HTTP fixture server, generated media helpers, manual fixture example |
| `apps/cli` | `kickdl` binary with `inspect`, `plan`, `download`, `resume`, `cancel`, `list` |
| `apps/desktop` | Tauri v2 shell (Rust commands + side effects) and React/TypeScript/Vite/Tailwind/Zustand UI |

See [todo.MD](todo.MD) for the current checklist state.

## Guides

- [Desktop app user guide](docs/DESKTOP_GUIDE.md)
- [CLI guide for agents](docs/CLI_GUIDE_FOR_AGENTS.md)
- [GitHub release and zip upload guide for agents](docs/RELEASING.md)
- Release workflow: [`.github/workflows/release.yml`](.github/workflows/release.yml)

## Requirements

- Rust 1.94 or newer (tested with 1.94.0 on Windows)
- FFmpeg and FFprobe (tested with FFmpeg 8.1) for exports. The portable folder
  includes `ffmpeg.exe` and `ffprobe.exe` next to `kickdl.exe`. Tool lookup uses
  `KICKDL_FFMPEG` / `KICKDL_FFPROBE` first, then the folder of the executable,
  then `PATH`.

## Build and check

```sh
cargo build --workspace
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

Cargo lockfile `Cargo.lock` pins the dependencies.

## Manual fixture demonstration

Start the loopback fixture server in one terminal:

```sh
# synthetic responses (transport tests only, not playable media)
cargo run -p kickdl-fixture --example serve_media -- synthetic 8787

# or generated marker media for playable exports
cargo run -p kickdl-fixture --example serve_media -- media 8787
```

Then run the CLI:

```sh
# plan only: playlists are fetched, media is not
cargo run -p kickdl -- --fixture plan --source fixture-vod-4h \
  --range 01:00:00-02:00:00 --range 02:30:00-03:00:00 --json

# download and export one merged accurate file (90 minutes)
cargo run -p kickdl -- --fixture download --source fixture-vod-4h \
  --range 01:00:00-02:00:00 --range 02:30:00-03:00:00 \
  --output merged --mode accurate --dest ./exports --encoder cpu

# download two separate files by default
cargo run -p kickdl -- --fixture download --source fixture-vod-4h \
  --range 01:00:00-02:00:00 --range 02:30:00-03:00:00 --dest ./exports

# cancel a running job through its owned job folder
cargo run -p kickdl -- cancel --dest ./exports --job-id <job-id>

# list persisted jobs for a destination
cargo run -p kickdl -- list --dest ./exports

# resume reuses verified cached resources
cargo run -p kickdl -- --fixture resume --source fixture-vod-4h \
  --range 01:00:00-02:00:00 --range 02:30:00-03:00:00 --dest ./exports
```

Use `--fixture` (or `KICKDL_FIXTURE=1`) to permit loopback HTTP. Without it,
only HTTPS remote URLs are accepted. Range IDs default to `A`, `B`, ... in
order. Use `--range NAME=HH:MM:SS-HH:MM:SS` to set an ID.

The full engine request JSON contract is in [spec.MD](spec.MD).

## Desktop app (scaffold)

The desktop shell keeps all range math and scheduling in the shared Rust engine.
Its Tauri commands (`inspect`, `plan`, `enqueue`, `pause`, `resume`, `cancel`,
`retry`, `list_jobs`, `cli_info`) run the `kickdl` CLI, throttle `job-progress`
events to four per second per job (stage changes are immediate), emit
`job-finished`, and return typed errors with recovery text. The React UI has
Source, Queue, History and Settings tabs. The Source tab accepts public Kick VOD
page links. Channel links and local paths are rejected there; the CLI still
accepts direct playlists, direct MP4 links and local files. See the
[desktop guide](docs/DESKTOP_GUIDE.md) and [CLI guide for agents](docs/CLI_GUIDE_FOR_AGENTS.md).

```sh
cd apps/desktop
bun install
bun run typecheck
bun test
bun run build
cargo check --manifest-path src-tauri/Cargo.toml
bun run tauri dev   # opens the desktop window (needs WebView2 and the CLI built)
```

The shell looks for `kickdl.exe` next to itself, in `target/debug` or
`target/release` of the workspace, or at `KICKDL_CLI`. Build the engine first with
`cargo build -p kickdl`. Pause writes the cooperative `.pause` marker into the
owned job folder; cancel uses the CLI `cancel` command. See
[docs/DESKTOP_GUIDE.md](docs/DESKTOP_GUIDE.md) for the desktop workflow and
[docs/CLI_GUIDE_FOR_AGENTS.md](docs/CLI_GUIDE_FOR_AGENTS.md) for every CLI
command and parameter.

### Portable prototype build

The current runnable versioned Windows folder prototype is in
[application/v0.2.0](application/v0.2.0/README.md). It contains the release
desktop executable with the embedded UI, `kickdl.exe`, the fixture server,
`ffmpeg.exe`, `ffprobe.exe`, their license notice, launchers, `VERSION.txt` and
checksums. The executables and FFmpeg files are ignored by git. The release
workflow downloads FFmpeg 8.1-full_build with a pinned SHA-256 check and builds
the zip on GitHub. `application/v0.1.0/` is kept as the earlier prototype
without VOD page resolution. To rebuild v0.2.0 locally:

```sh
cd apps/desktop && bun run build && cd ../..
cargo build --release -p kickdl
cargo build --release -p kickdl-fixture --example serve_media
cargo build --release --manifest-path apps/desktop/src-tauri/Cargo.toml --features custom-protocol
```

Copy the three rebuilt executables into `application/v0.2.0/` and refresh
`checksums.txt` for all five executables (`kickdl-desktop.exe`, `kickdl.exe`,
`serve_media.exe`, `ffmpeg.exe`, `ffprobe.exe`). The `custom-protocol` feature
embeds `apps/desktop/dist` so the release executable does not need the Vite dev
server. To build and upload a
GitHub zip release, push a `vX.Y.Z` tag or run the `release` workflow. See
[docs/RELEASING.md](docs/RELEASING.md) for the workflow and manual zip
instructions.

## Verification summary

Run from the repository root:

```sh
cargo test -p kickdl-downloader --test transport s1_ -- --nocapture
cargo test --workspace
```

Observed on 2026-12-17 with Rust 1.94.0 and FFmpeg 8.1 on Windows:

- S1 (`s1_exactly_900_distinct_media_requests`): plan made 0 media GETs and 2
  playlist GETs. Download made exactly 900 media GETs with GET only, no Range
  header, 900 distinct URLs = segments 601–1200 and 1501–1800. Zero requests for
  segments 1–600, 1201–1500, 1801–2400. A second run reused 900 resources and
  made 0 new media GETs.
- S2 (`s2_seven_second_fixture_773_segments`): 773 media GETs, 515 selected in
  range A and 258 in range B; local starts 3598 s and 8995 s; front trims 2 s
  and 5 s.
- S3 (`s3_accurate_trim_fetches_only_three_segments_and_matches_markers`): 3
  media GETs (`seg-0601.ts`–`seg-0603.ts`), front trim 4 s, tail trim 2 s,
  output 12 s, frame colors at 1 s / 4 s / 10 s matched red / orange / yellow.
- S4 (`s4_overlap_fetches_900_unique_segments`): 900 unique media GETs for
  ranges 01:00–02:00 and 01:30–02:30; nominal export 7200 s, unique transfer
  5400 s.
- S5 (`s5_resume_after_650_verified_and_corrupt_file`): after 650 verified
  resources and one corrupted cached file, 649 reused and 251 fetched; after
  corruption of a completed file, 899 reused and 1 fetched. CLI kill test
  (`s5_cli_kill_after_650_and_resume_fetches_250`): killed process after 650
  verified resources, resume fetched exactly 250 media resources and left 900
  verified files. The CLI kill test uses synthetic responses, so export fails
  after transport completes; that failure is expected for the transport proof.
- S6 (`s6_accurate_merged_export_5400s_and_join_marker`,
  `s6_accurate_separate_exports_3600_and_1800s`): merged output 5400 s with
  white marker before the join and cyan marker after the join; separate outputs
  3600 s and 1800 s; 900 media GETs.
- S7: byte-range test verified 206 responses, matching `Content-Range`, abort on
  ignored `Range` (200) before consuming the object, and rejection of a wrong
  `Content-Range`; missing media returned `not_found` without retry; complex
  fixture produced 1 shared init + 3 video + 3 audio requests across a
  discontinuity epoch. `s7_real_fmp4_separate_audio_discontinuity_export`
  exported a real fMP4 separate-audio fixture with discontinuity, variable audio
  durations and init maps to one 12 s h264/aac file. CLI byte-range test
  `s7_real_media_byte_range_hls_export_with_markers`: plan made 0 media
  requests; download made 3 GETs to `/byterange/all.ts`, all HTTP 206 with exact
  `Range` headers and matching bytes sent; the local manifest omitted remote
  `EXT-X-BYTERANGE` tags; accurate export was 12 s with red/orange/yellow frame
  markers.
- S8: local inspect/plan/download of a 20 s clip, 10 s accurate range trim,
  full copy, sanitized output name (`../evil` stayed inside the destination),
  and no-clobber naming on repeat. Direct MP4 inspect made 0 media requests,
  partial plan failed with `remote_mp4_partial_unsupported` and 0 requests,
  explicit full download made 1 GET and published `clip.mp4` then `clip (1).mp4`.
  Full HLS VOD test `s8_full_vod_real_media_export_with_markers`: 8 real
  marker segments downloaded with 8 GETs, one 48 s file exported, and
  red/orange/yellow/white frame markers matched. Unsupported Kick clip pages
  report capability errors with official links.
- Kick VOD page resolution on 2026-12-18: the resolver uses Kick's public web
  playback and VOD metadata endpoints through the normal Rust HTTP client.
  Deterministic loopback mock tests cover public, missing, subscriber-only, live
  and blocked responses. On this network, live `inspect` of
  `https://kick.com/rageftw/videos/01a2848e-6c00-70c4-8747-60238c0a35f8`
  returns `kick_request_blocked` (HTTP 403) because Kick's edge blocks the
  built-in client. The app does not bypass that block. Earlier live inspect,
  plan and download results used a curl fallback that has been removed.
- S9: transient 500 ×2 → 3 requests then success; persistent 500 → exactly 5
  requests then `http_error`; 429 with `Retry-After: 1` waited ≥ 0.9 s; 403
  triggered one renewal attempt then success (2 requests), and without renewal
  returned `needs_input` after 1 request; cancellation returned `cancelled`;
  low-space check failed before any media request; CLI `cancel` marker stopped
  a running download with error code `cancelled`. Cancel during encoding
  (`s9_cancel_marker_stops_encoding_and_kills_ffmpeg`): marker written during
  accurate FFmpeg encode returned `cancelled`, released the temp output file,
  and published no MP4. Failed encoding
  (`s9_failed_encoding_publishes_nothing_and_keeps_cache`): returned
  `media_error`, published no MP4, and kept verified cache. Stale `.part`
  cleanup removed only `.part` files in the owned job folder. Redirect test
  followed a safe relative redirect and rejected non-loopback HTTP and private
  IP redirects without requesting the target or leaking the token.
- Desktop UI update on 2026-12-18: the Source tab starts with no pre-filled
  ranges, Queue job cards show each range's start and end time, and the app
  logo is used as the header logo, favicon and Tauri app icon. The
  header/favicon asset is a 128×128 PNG (4,860 bytes) instead of the
  2048×2048 source. Completed
  The Source field starts empty, the Inspect button is 38 px high and aligns
  with the Source and Quality inputs, and the Encoder select is disabled in fast
  trim mode with a hint that fast mode does not use an encoder. The CLI skips
  encoder selection in fast mode. Queue cards now show an `Open folder` button that opens the folder containing
  the first exported file, and hide the speed/ETA row. The CLI `list` command
  includes saved outputs, so restored completed jobs also show the button.
  Observed in the Vite preview: the logo loaded, the Source tab showed the
  empty-range message, a queue card showed `A: start 01:00:00 · end 02:00:00`
  and `B: start 02:30:00 · end 03:00:00`, and both a completed card and a
  restored completed card with no report showed `Open folder` with no speed/ETA
  text. Desktop `bun run typecheck`, `bun test` (16 pass) and `bun run build`
  passed; the Tauri release build passed.
- Fast mode (`fast_mode_copies_and_reports_boundary_warning`): copied at a
  decodable boundary, reported 11 s effective for a 12 s request with a
  "fast mode" warning, 3 media requests.
- Query token redaction (`query_tokens_are_redacted_in_output_and_database`):
  `?token=supersecret-token-value` was absent from stdout, stderr and the SQLite
  database file.
- Pause marker (`pause_marker_holds_new_requests_until_removed`): 0 media
  requests were made while `.pause` existed in the owned job folder; 1 request
  was made after the marker was removed.

`cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D
warnings` and `cargo test --workspace` passed (65 tests). Provider tests use a
loopback mock server for public, missing, subscriber-only, live and blocked VOD
responses. Desktop checks observed on 2026-12-18: `bun run typecheck`, `bun test`
(14 tests) and `bun run build` passed; `cargo check --manifest-path
apps/desktop/src-tauri/Cargo.toml` passed. The packaged v0.2.0 desktop window
loaded from `http://tauri.localhost/`. Earlier `Inspect` on the supplied Kick
VOD page link showed `Type: kick_vod`, `Duration: 03:43:16.851`, the title and
channel; that check used the removed curl fallback. With the current CLI on
this network, `Inspect` returns `kick_request_blocked` (HTTP 403).

## License

The project is licensed under MIT OR Apache-2.0, at your option. See
[LICENSE.md](LICENSE.md).

## Third-party licenses and FFmpeg

`cargo metadata --format-version 1 --locked` listed 207 packages with no
missing license fields. All are permissive or notice licenses; `r-efi` offers
`MIT OR Apache-2.0 OR LGPL-2.1-or-later`. The portable folder in
`application/v0.2.0/` bundles the FFmpeg 8.1-full_build `ffmpeg.exe` and
`ffprobe.exe` (GPLv3, with libx264). It includes `FFMPEG_LICENSE.txt` (GNU GPLv3
text) and `FFMPEG_NOTICE.txt` (version, build and source links) in the same
folder. The engine needs libx264 for CPU accurate trimming, so an LGPL build
without libx264 cannot replace this build.

## Provider status and limitations

- **Kick channel lookup** is implemented against the documented
  `GET https://api.kick.com/public/v1/channels?slug={slug}` endpoint with a
  bearer token (`KICK_ACCESS_TOKEN` or `KICK_CREDENTIAL_BROKER`). The official
  docs list `channel:read` (user token) or an app access token. The lookup path
  is not verified against the live API here because no credentials were
  available.
- **Public Kick VOD page resolution** is implemented for links such as
  `https://kick.com/<channel>/videos/<id>` and legacy `/video/<id>` links. It
  uses Kick's public web playback and VOD metadata endpoints without login and
  resolves to the recording HLS playlist. Private and subscriber-only VODs are
  not supported. Kick's edge can reject the built-in Rust HTTP client with HTTP
  403. When that happens, the resolver returns a clear `kick_request_blocked`
  error and does not bypass the block. These web endpoints are not documented
  public API endpoints and can change.
- **Kick VOD listing, clip listing, clip resolution and channel download** are
  not supported. They return typed capability errors. Use the Creator Dashboard
  VODs page for your own VODs and the native Kick clip download action. The CLI
  can trim a local file; the desktop Source field accepts public Kick VOD links
  only.
- **Desktop app** was exercised in a running window on 2026-12-18 (inspect,
  plan, enqueue, pause, resume, cancel, retry, history, settings, restart,
  keyboard and drag range editing, overlap warnings, idle no-prefetch check). A
  portable folder prototype is in `application/v0.2.0/`, and its embedded-UI
  release build loaded without the Vite server. The earlier Kick VOD page
  Inspect smoke test used the removed curl fallback; the current CLI returns
  `kick_request_blocked` on this network. `application/v0.1.0/` passed the
  earlier fixture Inspect smoke test.
  The portable folder includes `ffmpeg.exe` and `ffprobe.exe`. There is no
  signed installer and no clean-machine smoke test without global FFmpeg yet.
- **Pause** uses a cooperative `.pause` marker in the owned job folder. The CLI
  has no `pause` subcommand (the desktop shell writes the marker). Pause only
  holds new downloads; an encoder run is not paused. Startup state
  reconciliation and a changed-source test are not implemented.
- **NVENC detection** runs a trial encode and falls back to CPU; it was not
  verified on NVIDIA hardware here. Tests use `--encoder cpu`.
- **Disk-full** is verified by the low-space precheck; a real mid-write disk-full
  is not included. Failed encoding is verified to publish nothing and keep the
  verified cache.
- **Byte-range real-media export** is verified with generated video-only
  marker segments; it was not tested against a remote real-world byte-range
  source. Real-media export tests also cover fMP4, init maps, separate audio
  and discontinuity.
- **Media markers** are colors per segment and a sine tone in test clips; there
  are no embedded timestamp overlays or time-coded audio markers.
- **URL guard** blocks non-HTTPS and private IP literals, blocks credentials in
  URLs, and revalidates redirect targets; it does not resolve DNS names to check
  for private addresses.
- **Retry-After** parses delta-seconds only, not HTTP dates.

## Owned data and cleanup

Each job owns `.kickdl/jobs/<job-id>/` under the destination. Resource files are
written as hidden `.part` files, verified by length/byte range and SHA-256, then
renamed and recorded in SQLite (`.kickdl/state.sqlite3`). Stale `.part` files in
the owned job folder are removed at the start of a run. Output files are
published by hard-link/no-overwrite rename with ` (n)` suffixes; existing user
files are never overwritten. Output names are sanitized for Windows (reserved
names, separators and traversal).
