# `kickdl` CLI guide for agents

This guide explains the `kickdl` commands and parameters for downloading with
the command-line tool. The CLI shares the same Rust engine as the desktop app
and also supports local files and direct HLS playlists that the desktop Source
field does not.

The packaged binary is `kickdl.exe` next to `kickdl-desktop.exe`. From the
repository, build it with:

```sh
cargo build --release -p kickdl
```

The result is `target/release/kickdl.exe` on Windows.

## Output and exit status

- Every command prints one pretty JSON document to **stdout**, whether it
  succeeds or fails. `--json` is accepted by `inspect`, `plan`, `download` and
  `resume`, but stdout is JSON with or without it.
- On success the JSON has `"ok": true` and `"command": "<command>"`. Exit status
  is `0`.
- On error the JSON has `"ok": false` and an `"error"` object with `kind`,
  `code`, `message` and `recovery`. A short error line goes to stderr. Exit
  status is `1`.
- During `download` and `resume`, progress events go to **stderr** as JSON
  lines. Each line includes `job_id`, `revision`, `stage`,
  `verified_resources`, `total_resources`, `bytes_downloaded`, `bytes_total`,
  `speed_bps` and `eta_secs` (some values can be `null`). Stages include `resolving`, `planning`,
  `downloading`, `processing`, `validating`, `completed`, `failed`,
  `cancelled`, `paused`, `needs_input` and `interrupted`.
- Parse the final stdout JSON for results. Read stderr lines only for progress
  and to learn `job_id` before a job finishes. Do not parse decorative text.
- Always quote source URLs and paths in the shell. Never put tokens in command
  arguments or logs. Use environment variables for tokens.

## Commands

| Command | Purpose | Downloads media? |
| --- | --- | --- |
| `inspect` | Resolve a source and show metadata and duration | No |
| `plan` | Build a download plan from playlists and report size/resources | No |
| `download` | Download planned media and export MP4 files | Yes |
| `resume` | Run the same request again and reuse verified cached media | Only missing pieces |
| `cancel` | Write a cancel marker for a running job | No |
| `list` | List saved jobs and outputs for a destination | No |

### `inspect`

```text
kickdl [GLOBAL] inspect --source <SOURCE> [--quality <QUALITY>] [--json]
```

Shows source metadata without fetching media. For a public Kick VOD page,
`source_type` is `kick_vod`, and the result includes `title`, `channel`,
`duration`, `duration_us`, `rendition`, `variants` and `media_requests: 0`.
For a direct HLS playlist, `source_type` is `hls_playlist`. For a local file,
`source_type` is `local_file` and FFprobe is used. For a direct MP4 link,
`source_type` is `direct_mp4` and the result says only `--full` download is
supported. Clip pages return `unsupported_page` with a recovery message.

Examples:

```sh
kickdl.exe inspect --source "https://kick.com/channel/videos/video-id" --json
kickdl.exe inspect --source "https://kick.com/channel/videos/video-id" --quality 720p
kickdl.exe --fixture inspect --source fixture-vod-4h --json
```

### `plan`

```text
kickdl [GLOBAL] plan --source <SOURCE> (--range <RANGE>... | --full)
  [--quality <QUALITY>] [--output separate|merged] [--mode accurate|fast]
  [--dest <FOLDER>] [--name <NAME>] [--json]
```

Builds the complete plan from playlists only. It makes **no media requests**.
The result includes `nominal_duration_us`, `unique_transfer_duration_us`,
`resource_count`, `estimated_bytes`, `playlists_fetched`, `ranges`,
`resources`, `unresolved_pre_roll` and `warnings`. Use this before `download`
to check ranges and estimate size.

Exactly one of `--range` or `--full` is required. `--full` cannot be combined
with `--range`.

Examples:

```sh
kickdl.exe plan --source "https://kick.com/channel/videos/video-id" \
  --range 01:00:00-02:00:00 --range 02:30:00-03:00:00 --json

kickdl.exe plan --source "https://kick.com/channel/videos/video-id" \
  --range A=01:00:00-02:00:00 --range B=02:30:00-03:00:00 \
  --quality 1080p --output merged --mode accurate --json

kickdl.exe --fixture plan --source fixture-vod-4h \
  --range A=01:00:00-02:00:00 --range B=02:30:00-03:00:00 --json
```

### `download`

```text
kickdl [GLOBAL] download --source <SOURCE> (--range <RANGE>... | --full)
  [--quality <QUALITY>] [--output separate|merged] [--mode accurate|fast]
  [--encoder auto|cpu|nvenc] [--dest <FOLDER>] [--name <NAME>] [--json]
```

Downloads only the planned media for the selected ranges, or the full source
when `--full` is set, then exports MP4 files. Verified resources are cached and
reused on retry or resume. Existing output files are never overwritten; a
numbered suffix is added.

The final JSON includes `job_id`, `job_dir`, `dest`, `download` counters,
`export.encoder`, `export.warnings` and `export.files` (each with `path`,
`duration_us`, `duration`, `size` and `sha256`).

Example:

```sh
kickdl.exe download \
  --source "https://kick.com/channel/videos/video-id" \
  --range A=01:00:00-02:00:00 --range B=02:30:00-03:00:00 \
  --quality 720p --output merged --mode accurate --encoder cpu \
  --dest "C:\Users\<you>\Videos\kickdl-out" --name "my-clip" --json
```

For a direct MP4 link, use `--full` only. Partial remote MP4 downloads are not
supported and return `remote_mp4_partial_unsupported`.

### `resume`

```text
kickdl [GLOBAL] resume --source <SOURCE> (--range <RANGE>... | --full)
  [--quality <QUALITY>] [--output separate|merged] [--mode accurate|fast]
  [--encoder auto|cpu|nvenc] [--dest <FOLDER>] [--name <NAME>] [--json]
```

Takes the same parameters as `download`. Pass the **same request** (source,
ranges or full, quality, output and mode) so the engine computes the same job
ID. It reuses verified cached resources and fetches only missing pieces. It
does not take a job ID. The returned `command` is `resume`.

```sh
kickdl.exe resume \
  --source "https://kick.com/channel/videos/video-id" \
  --range A=01:00:00-02:00:00 --quality 720p \
  --output separate --mode accurate --dest ./exports --json
```

### `cancel`

```text
kickdl cancel --dest <FOLDER> --job-id <JOB_ID>
```

Requests cancellation of a running job by writing a cancel marker in its owned
job folder under `<dest>/.kickdl/jobs/<job_id>/`. The job folder must already
exist. Use the `job_id` from a stderr progress event, a download report, or
`list`. During export, cancellation also stops FFmpeg. No `--json` flag is
needed; stdout is JSON.

```sh
kickdl.exe list --dest ./exports
kickdl.exe cancel --dest ./exports --job-id <job-id>
```

### `list`

```text
kickdl list [--dest <FOLDER>]
```

Lists persisted jobs for a destination, newest first. Each job includes its
saved `outputs` array. The default destination is `./exports`.

```sh
kickdl.exe list --dest ./exports
```

## Global options

Put these before or after the subcommand.

| Option | Default | Environment | Meaning |
| --- | --- | --- | --- |
| `--fixture` | off | `KICKDL_FIXTURE=1` | Enable explicit loopback HTTP fixture mode and fixture source IDs |
| `--fixture-base <URL>` | `http://127.0.0.1:8787` | `KICKDL_FIXTURE_BASE` | Base URL of the local fixture server |
| `--allow-loopback` | off | none | Allow loopback HTTP URLs for tests without a fixture source ID |
| `--help` | - | - | Show command help |
| `--version` | - | - | Show CLI version |

Do not use `--fixture`, `--allow-loopback`, or `KICKDL_FIXTURE` for normal Kick
downloads. Without them, remote sources must use HTTPS and private network
destinations are blocked.

## Download parameters

These parameters are shared by `plan` and `download`, and `resume` shares them
with `download` unless noted.

### Source

`--source <SOURCE>` is required.

| Source | Behavior |
| --- | --- |
| Public Kick VOD page, such as `https://kick.com/<channel>/videos/<id>` or `/video/<id>` | Resolves the public VOD to its HLS playlist, then supports inspect, plan, range download and full download. No Kick login is needed. HTTP 403 returns `kick_request_blocked`; do not try to bypass it. |
| Direct HTTPS `.m3u8` playlist | Supports inspect, plan, range download and full download. |
| Direct HTTPS `.mp4` URL | Inspect reports `direct_mp4`; `download` requires `--full`. Partial range download is unsupported. |
| Local file path that exists | CLI supports inspect, plan, trim and export locally. FFmpeg and FFprobe are required. The desktop Source field rejects local paths. |
| Kick channel slug or URL | `inspect` can return channel metadata only when `KICK_ACCESS_TOKEN` or `KICK_CREDENTIAL_BROKER` is set. Channel download and listing are unsupported. |
| Kick clip page | Unsupported. Returns an `unsupported_page` result or capability error. |

### Ranges

`--range <RANGE>` can be repeated. Formats:

```text
--range HH:MM:SS-HH:MM:SS
--range NAME=HH:MM:SS-HH:MM:SS
```

- `HH:MM:SS` needs at least two hour digits. Hours can be above 23.
- The CLI also accepts optional fractional seconds with 1 to 6 digits, such as
  `00:00:01.5`. The desktop UI uses whole seconds only.
- The end time is exclusive. Start must be before end, and end cannot pass the
  source duration. Duplicate range names and overlapping time ranges are
  validated: overlaps are allowed, but duplicate labels are not.
- If no name is given, labels are `A` through `Z`, then `R27`, `R28`, and so
  on. Use a name when an agent needs stable output IDs.
- Use `--full` instead of `--range` to download the whole source. Do not set
  both.

### Quality

`--quality <QUALITY>` defaults to `best`.

| Value | Meaning |
| --- | --- |
| `best` | Highest resolution, then highest bandwidth |
| `worst` | Lowest resolution, then lowest bandwidth |
| `720p`, `720`, `1080p`, `1080` | Match a variant height; choose the highest bandwidth at that height |
| `#N` | One-based variant number in the master playlist, for example `#2` |

A single-variant playlist uses its only variant. Use `inspect` to see available
`variants` before choosing `#N` or a height.

### Output layout

`--output separate|merged` defaults to `separate`.

- `separate`: one MP4 per range, named with the range label.
- `merged`: one MP4 with all ranges joined in the requested order.

Overlapping or repeated content is downloaded once and exported in each range.
The export order follows the order of `--range` arguments.

### Trim mode and encoder

`--mode accurate|fast` defaults to `fast`.

- `accurate`: re-encodes at exact start and end times. Cut points match whole
  seconds.
- `fast`: copies from the nearest keyframe. Faster, but the output can include
  extra material before or after each range. Export reports include a warning.
  Fast mode does not use an encoder.

`--encoder auto|cpu|nvenc` is available on `download` and `resume` and defaults
to `auto`.

- `auto`: try NVIDIA NVENC, then fall back to CPU libx264.
- `cpu`: libx264 software encoding. Use this for deterministic CI or machines
  without NVIDIA hardware.
- `nvenc`: NVIDIA hardware encoding only. Fails without supported hardware and
  FFmpeg NVENC support.

### Destination and output name

- `--dest <FOLDER>` defaults to `./exports`. The CLI creates the folder and
  stores job state in `<dest>/.kickdl/state.sqlite3` and job data in
  `<dest>/.kickdl/jobs/<job-id>/`.
- `--name <NAME>` sets an optional base name for exported files. Leave it out
  for default names. Unsafe filename characters are replaced. Existing output
  files are never overwritten; a numbered suffix is added automatically.

## Environment variables

| Variable | Used by | Meaning |
| --- | --- | --- |
| `KICKDL_FIXTURE` | CLI | Same as `--fixture` when set, for example `KICKDL_FIXTURE=1` |
| `KICKDL_FIXTURE_BASE` | CLI | Same as `--fixture-base` |
| `KICKDL_CLI` | Desktop app | Full path to `kickdl.exe` when it is not next to the desktop executable |
| `KICKDL_FFMPEG` | Engine and desktop app | Full path to `ffmpeg`. Overrides the bundled copy in the `kickdl.exe` folder and `PATH` |
| `KICKDL_FFPROBE` | Engine and desktop app | Full path to `ffprobe`. Overrides the bundled copy in the `kickdl.exe` folder and `PATH` |
| `KICK_ACCESS_TOKEN` | Kick provider | Bearer token for channel lookup only. Not required for public VOD pages. Never log or commit it. |
| `KICK_CREDENTIAL_BROKER` | Kick provider | Optional URL that returns `{"access_token":"..."}` for channel lookup only |

## JSON result structure

Common success fields:

```json
{
  "ok": true,
  "command": "download",
  "job_id": "…",
  "job_dir": "…",
  "download": {
    "total_resources": 900,
    "downloaded_count": 900,
    "reused_count": 0,
    "bytes_downloaded": 123,
    "bytes_total": 123
  },
  "export": {
    "encoder": "cpu",
    "warnings": [],
    "files": [
      {
        "path": "…",
        "duration_us": 3600000000,
        "duration": "01:00:00",
        "size": 123,
        "sha256": "…"
      }
    ]
  }
}
```

Common error shape:

```json
{
  "ok": false,
  "error": {
    "kind": "invalid_request",
    "code": "…",
    "message": "…",
    "recovery": "…",
    "retryable": false
  }
}
```

Important error codes and handling:

- `invalid_request`, `invalid_time`, `invalid_range_spec`: fix the arguments and
  do not retry unchanged.
- `kick_request_blocked`: Kick blocked metadata access with HTTP 403. Stop and
  report the block. Do not attempt a bypass.
- `unsupported_capability` / `remote_mp4_partial_unsupported`: the source or
  request is not supported. Change the request or source type.
- `needs_input`: credentials or renewed access are required. Ask the user.
- `cancelled`: the job was cancelled by a cancel marker or signal.
- `media_error`, `http_error`, `network_error`: inspect `recovery` and the
  stderr progress lines; retry only when `retryable` is not false or the error
  message says it is safe.

## Agent workflow

1. Run `inspect` first. Confirm `ok`, `source_type`, `duration` and any
   recovery text.
2. Run `plan` with the exact ranges and options. Confirm `resource_count`,
   estimated size and warnings. This step downloads no video.
3. Run `download` with the same request. Keep the `--dest` folder stable.
4. If the command is interrupted, run `resume` with the same request. Do not
   change ranges or quality, because that changes the job ID and cache scope.
5. To stop a running download, read `job_id` from stderr and call `cancel`
   with the same `--dest` folder. The CLI has no `pause` subcommand.
6. Save only the final JSON report. Never include access tokens, signed query
   strings or unrelated local paths in agent notes.

### Fixture example

Start the fixture server in another terminal:

```sh
serve_media.exe media 8787
```

Or from the repository:

```sh
cargo run -p kickdl-fixture --example serve_media -- media 8787
```

Then run with `--fixture`:

```sh
kickdl.exe --fixture inspect --source fixture-vod-4h --json
kickdl.exe --fixture plan --source fixture-vod-4h \
  --range A=01:00:00-02:00:00 --range B=02:30:00-03:00:00 --json
kickdl.exe --fixture download --source fixture-vod-4h \
  --range A=01:00:00-02:00:00 --range B=02:30:00-03:00:00 \
  --output merged --mode accurate --encoder cpu --dest ./exports --json
```

The fixture is generated test media, not a live Kick recording. Do not use
fixture mode for real Kick links.
