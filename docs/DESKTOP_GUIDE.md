# Kick Downloader desktop guide

Kick Downloader saves selected time ranges from a public Kick VOD link as MP4
files on your computer. Only the parts you choose are downloaded. The app does
not need a Kick login.

## Requirements

- Windows 10 or Windows 11 with Microsoft Edge WebView2 Runtime. Current
  Windows 10 and Windows 11 installs include it.
- FFmpeg and FFprobe for exports. The portable folder includes `ffmpeg.exe` and
  `ffprobe.exe` next to `kickdl.exe`. You can also set `KICKDL_FFMPEG` and
  `KICKDL_FFPROBE` to other full paths, or install FFmpeg on `PATH`.
- `kickdl-desktop.exe` and `kickdl.exe` in the same folder. The launcher
  `Start Kick Downloader.bat` sets this path for you.

To start the packaged app, double-click `Start Kick Downloader.bat`.

If you start `kickdl-desktop.exe` directly and want to use a different engine
file, set `KICKDL_CLI` to the full path of `kickdl.exe`.

## Supported links

Paste a public Kick VOD page link such as:

```text
https://kick.com/channel/videos/video-id
```

The app does not support:

- Private or subscriber-only VODs.
- Kick clip pages.
- Channel links. Open a VOD on the channel and paste the VOD link instead.
- Local media files in the desktop Source field. Use the command-line tool for
  local files.

Kick can block a metadata request with HTTP 403. When that happens, Inspect
shows `kick_request_blocked`. Wait and try again later. The app does not bypass
Kick's access controls.

## Download a VOD

1. Open the app and stay on the **Source** tab.
2. Paste the public Kick VOD link in **Source**.
3. Choose **Quality**: `best`, `worst`, or an available variant height. After
   **Inspect**, the height choices match the variants in the resolved link.
4. Click **Inspect**. The result shows the title and channel.
5. Add one or more ranges under **Ranges selected**, or tick **Download the
   full source**.
6. Choose **Output**, **Trim mode**, **Encoder**, **Destination folder** and an
   optional **Output name**.
7. Click **Plan (no download)** to check the plan without downloading video.
8. Click **Download**. The app switches to the **Queue** tab.

### Preview a VOD

After **Inspect**, the **Preview** panel shows the m3u8 playlist URL from the
inspect result. Use it to watch the VOD before you download.

- Use the player settings button (gear icon) to choose a height from the
  variants in the inspected link, then click **Play preview**.
- The custom player controls include play/pause, seek, volume, playback speed,
  fullscreen and **Stop**.
- Video streams to the player only while you watch. Preview does not save a
  video file or create a download job.
- The quality list uses the variants from the inspected link. If the loaded
  player level differs from the selected height, the player shows the height
  it is playing.
- Changing a range start or end moves the preview to that time. Clicking or
  dragging a timeline handle jumps the preview to that handle time. Seeking or
  playing the preview does not change any range.
- Click **Stop** to end the preview and release the stream.
- Switching tabs or inspecting another source also stops the preview.

The local fixture playlist has only a 360p stream, so both the Source quality
list and the preview quality list show only 360p.

### Set ranges

Range times use `HH:MM:SS` in whole seconds. The end time is not included.

- Click **+ Add range** to add a range from `00:00:00` to `00:01:00`.
- Type the start and end times, or drag the handles on the timeline.
- Focus a timeline handle and use the arrow keys to move by 1 second. Hold
  Shift to move by 10 seconds.
- In a time field, use the Up and Down arrow keys to move by 1 second. Hold
  Shift to move by 10 seconds.
- The range name is used in the output file name. For example, range `A`
  creates `export-A.mp4`.
- Use the arrow buttons to change the export order. Use the remove button to
  delete a range.
- Start must be before end, and end cannot pass the VOD duration.
- Overlapping ranges are allowed. Shared content is downloaded once and saved
  in each range.

### Output options

- **Separate MP4 files** saves one MP4 for each range.
- **One merged MP4** joins all ranges into one MP4 in the order shown.
- **Accurate** trim re-encodes at the exact start and end times. It is slower.
- **Fast** trim copies from the nearest keyframe. It is faster, but it can
  include extra footage before or after each range.
- **Encoder** applies to accurate trimming. `Auto` uses NVIDIA NVENC when
  available, then falls back to CPU. `CPU` uses libx264 and works on all
  machines. `NVENC` needs a supported NVIDIA GPU and FFmpeg NVENC support.
  Encoder selection is disabled in Fast mode.
- **Destination folder** is where exported MP4 files and job data are saved.
  The default is `./exports`.
- **Output name** is optional. Leave it empty to use the default names.

Existing output files are never overwritten. If a file with the same name
exists, the app adds a numbered suffix such as `export-A (1).mp4`.

### Plan result

**Plan (no download)** reads playlists only and does not download video. It
shows:

- **Requested duration**: total length of the requested ranges.
- **Transfer duration**: total media to download, with overlaps counted once.
- **Download pieces**: number of separate media pieces to download.
- **Estimated size**: approximate download size.
- Any plan warnings.

Use **Show JSON details** to see the full plan report.

## Queue controls

The **Queue** tab shows active and finished jobs for the current session.

- **Pause** stops new pieces. The current piece finishes first. An active
  export pass is not paused.
- **Resume** continues a paused or interrupted job from saved parts.
- **Cancel** stops the job and stops FFmpeg during export. Downloaded parts are
  kept so **Retry** can reuse them.
- **Retry** runs the job again and reuses already downloaded parts.
- **Open folder** opens the folder with the exported file.
- **Remove** hides the card. Files and job data on disk are not deleted.

Each job card shows the source, job ID, stage, ranges, download progress and any
error. Use **Show final report** to see the full job report as JSON.

## History

The **History** tab lists saved jobs for the selected destination folder. The
app reads the job database from `<destination>/.kickdl`. Change the folder to
view another destination, or click **Refresh** to reload the list.

## Settings

The **Settings** tab sets defaults for new Source requests:

- Default destination folder
- Default quality
- Default output layout
- Default trim mode
- Default encoder

Changes apply to new requests. They do not change jobs already in the Queue or
saved history.

**Local testing** options are for the local fixture server and generated test
media. They are on by default in this prototype. Turn off **Enable local test
sources** and **Allow local HTTP URLs for testing** for normal Kick use.

**Engine and tools** shows the engine path used by the app. Click **Check
engine** to check that the app can find `kickdl.exe`. The app finds FFmpeg and
FFprobe from `KICKDL_FFMPEG` and `KICKDL_FFPROBE`, the folder of `kickdl.exe`,
or `PATH`.

## Job data and cleanup

Each job stores its data under `<destination>/.kickdl/jobs/<job-id>/`. Job state
is stored in `<destination>/.kickdl/state.sqlite3`. Verified downloaded media is
kept after a failure or cancellation so the job can resume or retry later.

## Common problems

- **`kick_request_blocked`**: Kick returned HTTP 403 for the VOD metadata
  request. Wait and try again later. The app does not bypass the block.
- **FFmpeg or FFprobe was not found**: Keep `ffmpeg.exe` and `ffprobe.exe` next
  to `kickdl.exe`, install FFmpeg on `PATH`, or set `KICKDL_FFMPEG` and
  `KICKDL_FFPROBE`. Restart the app after changing environment variables.
- **Engine not found**: Keep `kickdl.exe` next to `kickdl-desktop.exe`, or set
  `KICKDL_CLI` to the full path of `kickdl.exe`. Then click **Check engine**.
- **Windows SmartScreen warning**: The portable executable is unsigned. Check
  that you downloaded it from the expected source before you run it.
- **Clip, channel or private VOD message**: The app supports public Kick VOD
  page links only.

## Limitations

- Public Kick VOD resolution uses Kick's public web player endpoints. These are
  not documented public API endpoints and can change.
- Channel lookup, VOD listing, clip listing, clip download and channel archive
  download are not supported by the desktop app.
- Fast mode can include extra footage at range boundaries.
- The portable folder includes FFmpeg 8.1-full_build and FFprobe 8.1-full_build
  (GPLv3, about 446 MB together). `KICKDL_FFMPEG` and `KICKDL_FFPROBE` override
  the included copies.
- The portable release is not a signed installer. A clean-machine test without
  a global FFmpeg install is not included.
