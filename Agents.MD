# Kick VOD downloader | Instructions for the coding agent

Read [spec.MD](spec.MD) for behavior and [todo.MD](todo.MD) for delivery order. Inspect the repository and existing agent instructions before editing. Preserve unrelated changes. If the repository is empty, create the Cargo workspace described in the spec.

## First assignment

Build a runnable Rust CLI that proves selective fetching against a local HTTP fixture. Start with milestones 0–2. Run the network assertions before building the desktop UI. Continue through the remaining milestones unless the user limits scope. Keep independent work moving if Kick access is unavailable.

The key demonstration uses a four-hour playlist and two ranges. The HTTP server must see exactly 900 distinct media requests in a clean run, with zero requests for segments 1–600, 1201–1500 or 1801–2400. Checking output length alone cannot prove this. See test S1.

## Engineering rules

- Keep all range math and scheduling in Rust. Share the same implementation between CLI and Tauri. React edits the request and displays events.
- Build a complete plan before media I/O. Never pass a remote master playlist to FFmpeg or FFprobe. Give them only verified local inputs. No hidden full download, even on failure.
- Isolate provider changes. Use documented access and user-authorized sources. A channel URL, a playback page and a media URL are distinct inputs. Never fabricate API responses or label a fixture as live.
- Use checked integer time arithmetic. Treat indexes in user examples as one-based ordinals. Keep HLS sequence numbers separate. Preserve the original export order when deduplicating network requests.
- Stream to disk with bounded concurrency. Avoid blocking the async runtime, buffering entire videos, or spawning an unbounded task per segment.
- Use typed errors with a recovery action. Redact credentials and URL queries from errors, tracing, SQLite and crash reports. Pass subprocess arguments directly, without shell interpolation.
- Never overwrite user files silently. Restrict cleanup to owned job directories. Keep recoverable data after failure.
- Keep tests deterministic and independent of Kick credentials. Use generated media and a loopback HTTP server. Do not bundle third-party recordings.

## Guides and GitHub releases

- `docs/DESKTOP_GUIDE.md` is the user guide for the desktop app.
- `docs/CLI_GUIDE_FOR_AGENTS.md` explains CLI commands, parameters and JSON output for agents.
- `docs/RELEASING.md` explains how to build the portable zip, upload it to GitHub and verify the release.

Use `.github/workflows/release.yml` for releases. It runs on a Windows runner for tag `vX.Y.Z` or `workflow_dispatch`. Before a release, update the version in `Cargo.toml`, `apps/desktop/package.json`, `apps/desktop/src-tauri/tauri.conf.json` and `apps/desktop/src-tauri/Cargo.toml`; the workflow fails if they do not match. The workflow attaches `KickDownloader-vX.Y.Z-windows-x64.zip` and its checksum file to the GitHub Release.

Only push, tag, create repositories or publish releases when the user asks. Use the user's existing `gh` authentication and never commit or print tokens. Do not put `.old` files, build folders, exports, job data or secrets in a release. Verify the release URL, assets and checksums after upload. See [docs/RELEASING.md](docs/RELEASING.md) for exact commands and the manual fallback.

## Verification and handoff

Run relevant checks after each milestone. From the workspace root use:

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

Once the desktop app exists, run its Bun scripts for typecheck, tests and build. Run media integration tests with FFmpeg and FFprobe installed. Record skipped checks and the exact reason. GUI packaging needs a Windows smoke test before claiming a Windows release. Release zip uploads follow [docs/RELEASING.md](docs/RELEASING.md).

Update [todo.MD](todo.MD) only after observing the corresponding result. For each milestone report changed files, commands, measured request counts, output durations where applicable, and remaining limitations. Keep the spec and examples synchronized. Separate working features from provider-dependent work. Never claim API-only channel downloading based on local tests.
