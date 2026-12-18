# Kick Downloader v0.1.0 prototype

This is a runnable Windows prototype of Kick Downloader. The desktop executable
contains the built React UI and calls the shared Rust engine (`kickdl.exe`) that
sits next to it.

## Files

| File | Purpose |
| --- | --- |
| `kickdl-desktop.exe` | Tauri desktop window with Source, Channel, Queue, History and Settings tabs |
| `kickdl.exe` | Shared Rust engine CLI: `inspect`, `plan`, `download`, `resume`, `cancel`, `list` |
| `serve_media.exe` | Local fixture HTTP server for testing without Kick credentials |
| `Start Kick Downloader.bat` | Starts the desktop window and points `KICKDL_CLI` to the local `kickdl.exe` |
| `Start Fixture Server.bat` | Starts the fixture server on `http://127.0.0.1:8787` with generated test media |
| `VERSION.txt` | Prototype version and build date |
| `checksums.txt` | SHA-256 checksums of the three executables |

## Requirements

- Windows 10 or Windows 11 with Microsoft Edge WebView2 Runtime. Current Windows
  10/11 installs include it.
- FFmpeg and FFprobe available on `PATH`, or set `KICKDL_FFMPEG` and
  `KICKDL_FFPROBE` to their full paths. Exports and the fixture media generator
  need them. FFmpeg is not bundled in this folder.
- No installer is included. The executables are an unsigned prototype build, so
  Windows SmartScreen may show a warning.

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
   - Click `Inspect` to see `Type: hls_playlist` and `Duration: 04:00:00`.
   - Set ranges in `HH:MM:SS` whole seconds, or tick the full-source box.
   - Click `Plan (playlists only)` to check the plan without fetching media.
   - Click `Download` to start the job and switch to the Queue tab.
4. Fixture options (`Enable fixture sources and loopback HTTP` and
   `Allow loopback HTTP URLs`) are on by default so the local demo works. Turn
   them off in Settings for normal use.

## Command line

`kickdl.exe` works by itself too:

```bat
kickdl.exe --fixture inspect --source fixture-vod-4h --json
kickdl.exe --fixture plan --source fixture-vod-4h --range A=01:00:00-02:00:00 --json
```

Use `--range NAME=HH:MM:SS-HH:MM:SS` or `--range HH:MM:SS-HH:MM:SS`. Desktop
range selection uses whole seconds.

## Prototype limits

- Kick channel lookup needs `KICK_ACCESS_TOKEN` or `KICK_CREDENTIAL_BROKER`.
  Kick VOD listing, clip listing, media resolution and channel media download
  are not documented public API capabilities here. The Channel tab returns a
  typed capability error and official links for those cases.
- Local media files and direct HTTPS HLS playlists can be used from the Source
  tab. Fixture ids and plain loopback `http://` URLs need the fixture options.
- Pause is cooperative: it stops new segments and lets the current segment
  finish. An active encoder pass is not paused.
- Existing output files are never overwritten; a numbered suffix is added.
- Job state and cached media live in `<destination>\.kickdl\`.
- Packaging is a portable folder prototype, not an installer or signed release.
  No clean-machine test without global FFmpeg was done.
