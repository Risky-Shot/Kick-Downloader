# Kick Downloader v0.2.0 prototype

This is a runnable Windows prototype of Kick Downloader. The desktop executable
contains the built React UI and calls the shared Rust engine (`kickdl.exe`) that
sits next to it.

Version 0.2.0 adds public Kick VOD page resolution. You can paste a link such as
`https://kick.com/rageftw/videos/01a2848e-6c00-70c4-8747-60238c0a35f8` and
inspect, plan and download selected ranges without a Kick login. If Kick blocks
the metadata request with HTTP 403, Inspect returns a clear
`kick_request_blocked` error. The app does not bypass Kick's access controls.

## Files

| File | Purpose |
| --- | --- |
| `kickdl-desktop.exe` | Tauri desktop window with Source, Queue, History and Settings tabs |
| `kickdl.exe` | Shared Rust engine CLI: `inspect`, `plan`, `download`, `resume`, `cancel`, `list` |
| `serve_media.exe` | Local fixture HTTP server for testing without Kick credentials |
| `ffmpeg.exe` | FFmpeg 8.1-full_build for exports |
| `ffprobe.exe` | FFprobe 8.1-full_build for media checks |
| `FFMPEG_LICENSE.txt` | GNU GPLv3 license text for FFmpeg |
| `FFMPEG_NOTICE.txt` | FFmpeg version, build and source links |
| `Start Kick Downloader.bat` | Starts the desktop window and points `KICKDL_CLI` to the local `kickdl.exe` |
| `Start Fixture Server.bat` | Starts the fixture server on `http://127.0.0.1:8787` with generated test media |
| `VERSION.txt` | Prototype version and build date |
| `checksums.txt` | SHA-256 checksums of the five executables |

## Requirements

- Windows 10 or Windows 11 with Microsoft Edge WebView2 Runtime. Current
  10/11 installs include it.
- FFmpeg and FFprobe are included in the release zip as `ffmpeg.exe` and
  `ffprobe.exe` (FFmpeg 8.1-full_build, GPLv3). They are not stored in the git
  repository because each file is over 200 MB; the release workflow downloads
  and checks them. `kickdl.exe` and `serve_media.exe` use them from their own
  folder. To use other binaries, set `KICKDL_FFMPEG` and `KICKDL_FFPROBE`, or
  install FFmpeg on `PATH`.
- No installer is included. The executables are an unsigned prototype build, so
  Windows SmartScreen may show a warning.

## Download a Kick VOD page

1. Double-click `Start Kick Downloader.bat`.
2. On the Source tab, paste a public VOD page link, for example:
   `https://kick.com/rageftw/videos/01a2848e-6c00-70c4-8747-60238c0a35f8`
3. Choose quality (`best`, `worst`, or a height from the inspected link).
4. Click `Inspect`. The result shows the channel and title. The range editor
   uses the resolved duration.
5. Set one or more ranges in `HH:MM:SS` whole seconds, or tick the full-source
   box. Only the selected segments are fetched.
6. Click `Plan (no download)` to check the plan without fetching media.
7. Click `Download` to start the job and switch to the Queue tab.

Public VODs work without a Kick login. Private and subscriber-only VODs are not
supported. Kick can block automated metadata requests with HTTP 403. If that
happens, Inspect shows `kick_request_blocked`; try again later. The app does not
bypass the block. Clip pages are not supported. The desktop Source field also
rejects channel links and local paths.

## Run the fixture demo

1. Double-click `Start Fixture Server.bat`. Keep its window open. It prints the
   fixture base URL and serves `fixture-vod-4h` with generated marker media.
2. Double-click `Start Kick Downloader.bat`. The window opens directly; no Vite
   or Node server is needed.
3. On the Source tab:
   - Source: `fixture-vod-4h`
   - Quality: `best`
   - Destination folder: a folder you can write to, for example
     `C:\Users\<you>\Videos\kickdl-demo`
   - Click `Inspect` to load the 04:00:00 timeline.
   - Set ranges in `HH:MM:SS` whole seconds, or tick the full-source box.
   - Click `Plan (no download)` to check the plan without fetching media.
   - Click `Download` to start the job and switch to the Queue tab.
4. Local testing options (`Enable local test sources` and
   `Allow local HTTP URLs for testing`) are on by default so the local demo
   works. Turn them off in Settings for normal use.

## Command line

`kickdl.exe` works by itself too:

```bat
kickdl.exe inspect --source "https://kick.com/rageftw/videos/01a2848e-6c00-70c4-8747-60238c0a35f8" --json
kickdl.exe plan --source "https://kick.com/rageftw/videos/01a2848e-6c00-70c4-8747-60238c0a35f8" --range 00:00:00-00:00:10 --quality 720p --json
kickdl.exe download --source "https://kick.com/rageftw/videos/01a2848e-6c00-70c4-8747-60238c0a35f8" --range 00:00:00-00:00:10 --quality 720p --mode accurate --dest "C:\Users\<you>\Videos\kickdl-demo" --json
kickdl.exe --fixture inspect --source fixture-vod-4h --json
kickdl.exe --fixture plan --source fixture-vod-4h --range A=01:00:00-02:00:00 --json
```

Use `--range NAME=HH:MM:SS-HH:MM:SS` or `--range HH:MM:SS-HH:MM:SS`. Desktop
range selection uses whole seconds.

## Prototype limits

- Kick VOD page resolution uses Kick's public web player endpoints, not a
  documented public API. It can stop working if Kick changes those endpoints.
  The desktop Source field is for public Kick VOD page links. Use the CLI for
  local files and direct HLS playlists.
- If Kick blocks a metadata request with HTTP 403, the app returns a clear
  `kick_request_blocked` error and does not bypass the block.
- Private and subscriber-only VODs are not supported. Clip listing, clip
  resolution, VOD listing and channel media download are not supported.
- Kick channel lookup needs `KICK_ACCESS_TOKEN` or `KICK_CREDENTIAL_BROKER`.
- The desktop Source field accepts public Kick VOD links and local fixture ids.
  Use the CLI for local files and direct HTTPS HLS playlists.
- Pause is cooperative: it stops new segments and lets the current segment
  finish. An active encoder pass is not paused.
- Existing output files are never overwritten; a numbered suffix is added.
- Job state and cached media live in `<destination>\.kickdl\`.
- Packaging is a portable folder prototype, not an installer or signed release.
  The bundled FFmpeg and FFprobe add about 446 MB. No clean-machine test without
  a global FFmpeg install was done.
