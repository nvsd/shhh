# Releasing Shhh

## How Shhh ships today

`.github/workflows/release.yml` builds and publishes a GitHub Release on every push to `main`
(as `latest`) and on every `v*` tag:

- **macOS (Apple silicon):** `scripts/bundle-mac.sh` builds `Shhh.app` (`app.shhh.desktop`,
  executable `shhh`) with its helpers (`shhh-cli`, `shhh-gm`, `shhh-web`, `shhh-auth`), packed as
  `Shhh-macos-arm64.tar.gz`. The Google Messages helper also ships on its own as
  `shhh-gm-macos-arm64`, for building on a Mac without Go.
- **Linux (x86_64):** the release binaries in `shhh-linux-x86_64.tar.gz`.
- `SHA256SUMS.txt` lists every artifact's checksum.

The app's updater (`apps/desktop/src/updater.rs`) reads these GitHub Releases.

`.github/workflows/check-desktop.yml` runs `scripts/guardrails.sh` and `cargo check --workspace`
on every pull request and push to `main`.

## The signed, multi-platform pipeline (not wired up yet)

The repository also carries a fuller release pipeline, built on Rune's updater, for when Shhh
needs signed builds on every platform and delta updates. It is renamed for Shhh but no workflow
calls it yet:

| Piece | What it does |
| --- | --- |
| `.github/workflows/_build-desktop.yml` | Reusable build of the desktop app per OS and architecture. |
| `apps/desktop/scripts/build-app.sh`, `validate-app.sh` | Builds and checks `Shhh.app` / `Shhh Dev.app` for a channel. |
| `apps/desktop/scripts/package-linux.sh` | AppImage, `.deb`, `.rpm` and `.tar.zst` for Linux. |
| `apps/desktop/scripts/release.ps1` | Windows build. |
| `crates/win-install` | Per-user Windows install, uninstall and `shhh://` registration. |
| `.github/release/sign-macos-bundle.sh` | Developer ID signing, notarization and DMG for macOS. |
| `.github/release/sign-windows-archive.ps1` | Authenticode signing for Windows. |
| `.github/release/generate-desktop-deltas.sh`, `crates/update-delta` | Binary delta updates between releases. |
| `.github/release/lib.sh` | Shared helpers, including publishing to the update server. |

Channels and identities:

| Channel | App name | Bundle / app id | Link scheme |
| --- | --- | --- | --- |
| `stable` | Shhh | `app.shhh.desktop` | `shhh` |
| `dev` | Shhh Dev | `app.shhh.desktop.dev` | `shhh` |
| `beta` | Shhh Beta | `app.shhh.desktop.beta` | `shhh-beta` |
| local builds | Shhh Dev | `app.shhh.desktop.local` | `shhh-local` |

Before it can run, it needs:

1. **An update server.** Publishing, feeds and deltas go through `SHHH_UPDATE_ORIGIN`
   (feeds under `/update`, files under `/files`). There isn't one yet, so the scripts stop with a
   clear error until it is set.
2. **Signing.** An Apple Developer ID team (`SEER_TEAM_ID` and its certificate) for macOS, and an
   Authenticode certificate for Windows.
3. **A calling workflow** that runs the build, sign, publish and delta jobs in order.
