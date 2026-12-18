# Release and GitHub upload guide for agents

Use this guide to build the Windows portable release and upload it to GitHub as
a zip release. Only publish when the user asks for a release or upload.

## What the release contains

The release archive is named:

```text
KickDownloader-vX.Y.Z-windows-x64.zip
```

It contains one top-level folder, `KickDownloader-vX.Y.Z-windows-x64/`, with:

| File | Purpose |
| --- | --- |
| `kickdl-desktop.exe` | Desktop app with the embedded frontend |
| `kickdl.exe` | Command-line engine |
| `serve_media.exe` | Local fixture server for tests |
| `ffmpeg.exe` | Bundled FFmpeg 8.1-full_build (GPLv3) for exports |
| `ffprobe.exe` | Bundled FFprobe 8.1-full_build (GPLv3) for media checks |
| `FFMPEG_LICENSE.txt` | GNU GPLv3 license text for FFmpeg |
| `FFMPEG_NOTICE.txt` | FFmpeg version, build and source links |
| `Start Kick Downloader.bat` | Starts the desktop app and points it at the local `kickdl.exe` |
| `Start Fixture Server.bat` | Starts the local fixture server on port 8787 |
| `README.md` | Copy of `docs/DESKTOP_GUIDE.md` |
| `CLI_GUIDE_FOR_AGENTS.md` | Copy of `docs/CLI_GUIDE_FOR_AGENTS.md` |
| `VERSION.txt` | Version, build date and commit |
| `checksums.txt` | SHA-256 checksums of the five executables |

The release page also gets
`KickDownloader-vX.Y.Z-windows-x64.checksums.txt`.

Do **not** include `.old` files, `target/`, `apps/desktop/dist/`, `node_modules/`,
`.kickdl/`, exported videos, logs, `.env` files, tokens, or private keys in the
archive or git commit.

## Before you release

The version must match in all four files:

- `Cargo.toml` (`[workspace.package] version`)
- `apps/desktop/package.json` (`version`)
- `apps/desktop/src-tauri/tauri.conf.json` (`version`)
- `apps/desktop/src-tauri/Cargo.toml` (`version`)

The release workflow fails if these four values do not match. It also fails
when a pushed tag does not equal `vX.Y.Z` for the workspace version.

Run the normal checks before you tag:

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cd apps/desktop && bun run typecheck && bun test && bun run build
```

## Automated release with GitHub Actions

The workflow is [`.github/workflows/release.yml`](../.github/workflows/release.yml).
It runs on `windows-latest` and:

1. Checks that all four version files match and that the tag matches the
   version.
2. Builds the frontend with Bun.
3. Builds `kickdl.exe`, `serve_media.exe` and `kickdl-desktop.exe` in release
   mode.
4. Downloads FFmpeg 8.1-full_build, verifies its pinned SHA-256 checksum, and
   extracts `ffmpeg.exe` and `ffprobe.exe`.
5. Stages the portable folder, writes `VERSION.txt`, and writes
   `checksums.txt`.
5. Creates the zip archive with PowerShell `Compress-Archive`.
6. Creates the GitHub Release for tag `vX.Y.Z` and uploads the zip and checksums.
   If the release already exists, it uploads the assets with `--clobber`.

Executables and FFmpeg binaries are not stored in git (GitHub rejects files over
100 MB). The workflow downloads the pinned FFmpeg archive from the
`GyanD/codexffmpeg` 8.1 release and checks its SHA-256 before staging.

The workflow needs `contents: write` permission. It uses the built-in
`GITHUB_TOKEN`; do not add a personal token to the repository. The workflow only
uploads when a tag `v*` is pushed or when a user with write access runs
`workflow_dispatch`.

### One-time repository setup

The workspace must be a git repository with a GitHub remote. Check first:

```sh
git status
git remote -v
gh auth status
```

If there is no `.git` folder and the user wants a new repository, ask before
creating anything on GitHub. After the user approves:

```sh
git init -b main
git add .
git commit -m "Initial commit"
gh repo create <owner>/<repo> --private --source=. --remote=origin --push
```

If the repository already exists:

```sh
git remote add origin https://github.com/<owner>/<repo>.git
git push -u origin main
```

Never put a token in the remote URL. Use the user's existing `gh` login or
`GH_TOKEN` from the environment, and never print the token.

### Tag and push a release

After the version files are updated, checks pass, and the changes are committed:

```sh
git push origin main
git tag vX.Y.Z
git push origin vX.Y.Z
```

Watch the workflow:

```sh
gh run list --workflow release.yml --limit 5
gh run watch <run-id>
```

If the workflow fails, read the failed log:

```sh
gh run view <run-id> --log-failed
```

Fix the cause, push the fix, delete the failed tag only if the user agrees, then
push the tag again. Do not force-push an existing release tag without the
user's approval.

### Run the workflow without a new tag

`workflow_dispatch` uses the version already in the four version files. After
committing and pushing `main`:

```sh
gh workflow run release.yml --ref main
gh run list --workflow release.yml --limit 1
```

The workflow creates or updates the GitHub Release for `vX.Y.Z` and attaches the
zip and checksums. You can also start it from the GitHub **Actions** page.

## Manual build and zip fallback

Use this when GitHub Actions is unavailable, or when you need to test the
package locally. Run commands from the repository root.

### Build

```sh
cd apps/desktop
bun install --frozen-lockfile
bun run typecheck
bun test
bun run build
cd ../..
cargo build --release --locked -p kickdl
cargo build --release --locked -p kickdl-fixture --example serve_media
cargo build --release --locked --manifest-path apps/desktop/src-tauri/Cargo.toml --features custom-protocol
```

### Stage the folder and checksum file

Set `VERSION` to the version in the four version files:

```sh
VERSION=0.2.0
STAGE="release/KickDownloader-v${VERSION}-windows-x64"
rm -rf "$STAGE" "release/KickDownloader-v${VERSION}-windows-x64.zip"
mkdir -p "$STAGE"
cp target/release/kickdl.exe "$STAGE/"
cp target/release/examples/serve_media.exe "$STAGE/"
cp apps/desktop/src-tauri/target/release/kickdl-desktop.exe "$STAGE/"
if [ ! -f application/v0.2.0/ffmpeg.exe ] || [ ! -f application/v0.2.0/ffprobe.exe ]; then
  curl -fsSL -o ffmpeg-8.1-full_build.zip \
    https://github.com/GyanD/codexffmpeg/releases/download/8.1/ffmpeg-8.1-full_build.zip
  echo "587b1c37de29c5003d01cf65da10001bac43a58b88e61af0fc77c61daff04761 *ffmpeg-8.1-full_build.zip" | sha256sum -c -
  rm -rf ffmpeg-dist && mkdir -p ffmpeg-dist
  unzip -q ffmpeg-8.1-full_build.zip -d ffmpeg-dist
  FFMPEG_BIN="$(dirname "$(find ffmpeg-dist -type f -name ffmpeg.exe | head -n 1)")"
  cp "$FFMPEG_BIN/ffmpeg.exe" "application/v0.2.0/"
  cp "$FFMPEG_BIN/ffprobe.exe" "application/v0.2.0/"
  rm -rf ffmpeg-dist ffmpeg-8.1-full_build.zip
fi
cp "application/v0.2.0/ffmpeg.exe" "$STAGE/"
cp "application/v0.2.0/ffprobe.exe" "$STAGE/"
cp "application/v0.2.0/FFMPEG_LICENSE.txt" "$STAGE/"
cp "application/v0.2.0/FFMPEG_NOTICE.txt" "$STAGE/"
cp "application/v0.2.0/Start Kick Downloader.bat" "$STAGE/"
cp "application/v0.2.0/Start Fixture Server.bat" "$STAGE/"
cp docs/DESKTOP_GUIDE.md "$STAGE/README.md"
cp docs/CLI_GUIDE_FOR_AGENTS.md "$STAGE/CLI_GUIDE_FOR_AGENTS.md"
printf 'Version: %s\nBuild date: %s\nCommit: %s\n' \
  "$VERSION" "$(date -u +%Y-%m-%d)" "$(git rev-parse --short HEAD 2>/dev/null || echo manual)" > "$STAGE/VERSION.txt"
(cd "$STAGE" && sha256sum kickdl-desktop.exe kickdl.exe serve_media.exe ffmpeg.exe ffprobe.exe > checksums.txt)
cp "$STAGE/checksums.txt" "release/KickDownloader-v${VERSION}-windows-x64.checksums.txt"
```

Check the staging folder before you zip it:

```sh
ls -la "$STAGE"
(cd "$STAGE" && sha256sum -c checksums.txt)
```

### Create the zip

On Windows with PowerShell:

```powershell
Compress-Archive -Path "release/KickDownloader-v0.2.0-windows-x64" -DestinationPath "release/KickDownloader-v0.2.0-windows-x64.zip" -Force
```

Check the archive contents:

```powershell
Add-Type -AssemblyName System.IO.Compression.FileSystem
[System.IO.Compression.ZipFile]::OpenRead("release/KickDownloader-v0.2.0-windows-x64.zip").Entries | Select-Object FullName, Length
```

### Upload with GitHub CLI

Check authentication first. Do not paste tokens into the chat or commit them:

```sh
gh auth status
```

Create a new release and upload the zip and checksums:

```sh
gh release create vX.Y.Z \
  "release/KickDownloader-vX.Y.Z-windows-x64.zip" \
  "release/KickDownloader-vX.Y.Z-windows-x64.checksums.txt" \
  --title "Kick Downloader vX.Y.Z" \
  --generate-notes
```

If the release already exists, replace only its assets:

```sh
gh release upload vX.Y.Z \
  "release/KickDownloader-vX.Y.Z-windows-x64.zip" \
  "release/KickDownloader-vX.Y.Z-windows-x64.checksums.txt" \
  --clobber
```

If the tag does not exist yet, `gh release create vX.Y.Z` creates it at the
default branch. Make sure the commit contains the matching version files.

## After upload

Verify the release and assets:

```sh
gh release view vX.Y.Z --json tagName,url,isDraft,isPrerelease,assets
```

Download the asset once and check it when the user needs proof:

```sh
mkdir -p release/download-check
gh release download vX.Y.Z --pattern "KickDownloader-vX.Y.Z-windows-x64.zip" --dir release/download-check
```

Report the release URL, asset names, commit, and checksums. If the workflow or
upload failed, say so and include the failed command or run ID. Do not claim a
successful release from a local zip alone.

## Agent rules for GitHub work

- Do not run `git push`, create a tag, create a repository, or publish a release
  unless the user asks for that action.
- Use the user's existing GitHub authentication. Never write tokens into files,
  commit messages, remotes or chat output.
- Do not commit generated build output or secrets. `.gitignore` ignores
  `target/`, `dist/`, `node_modules/`, `*.exe`, `*.old`, `release/`, `exports/`
  and `.kickdl/`.
- Do not overwrite an existing release tag or force-push. Use `--clobber` only
  to replace release assets when the user wants the same release rebuilt.
- Keep release notes short and factual: what changed, known limits and checks
  run. Do not describe untested behavior as working.
