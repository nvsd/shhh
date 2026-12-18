# Fast Builds

Keep local and multi-machine compile times, RAM usage, and `target/` churn low without changing production release quality.

## 1. Fast Rust dev loop

`scripts/dev-fast.sh` (or `pwsh scripts/dev-fast.ps1`) runs the app with the `dev-fast` profile:
`debug = 0` on workspace crates and 64 codegen units (Windows MSVC still emits a PDB for std/CRT).
Arguments after the script go to the app.

```sh
# macOS / Linux
scripts/dev-fast.sh
SHHH_DEV_SCCACHE=1 scripts/dev-fast.sh         # cross-worktree sccache remap (/w)
```

```powershell
# Windows (pwsh)
pwsh scripts/dev-fast.ps1
pwsh scripts/dev-fast.ps1 -Sccache                 # cross-worktree sccache remap (/w)
```

On macOS, `apps/desktop/scripts/dev.sh` builds with `dev-fast`, installs `Shhh Dev.app` into
`~/Applications` and relaunches it (`--release` for the release profile).

Workspace `dev` builds default to `debug = "line-tables-only"` (preserving `file:line` backtraces without full local-variable/type debuginfo; pass `--config profile.dev.debug=2` when stepping through locals in a debugger). In Cargo, `[profile.dev.package."*"]` takes precedence over `build-override` for external crates, so `[profile.dev.build-override]` (`opt-level = 0`, `debug = false`) keeps **workspace build scripts** and workspace host build-deps unoptimized, while `[profile.dev.package."*"]` sets `opt-level = 2`, `debug = false`, and `codegen-units = 32` (unifying host and target external deps in `dev-fast` instead of splitting them at `16` vs `64`; `opt-level = 1` is avoided until the toolchain moves past `rustc 1.99.1`, which miscompiles a safe `#[derive(PartialEq)]` comparison on AArch64 at `-O1`; `0` and `2` are both safe). Explicit `opt-level = 0` overrides drop external proc-macros/build-deps, cold tooling/OS-shell/non-streaming target crates (`rune-devtools`, `rune-shell`, `rune-headless`, `rune-wgsl`, `rune-update`), and the background-worker `wasmi*`/`wasmparser`/`libm`/`spin` LaTeX sandbox out of `-O2` in `dev` (`rune-mermaid` stays at `-O2` for live streaming Markdown; release profiles are unchanged). Full `opt-level = 3` in `dev` stays only on the frame-hot crates (`rune-cpu-boot`, `rune-paint`, `rune-text`, `rune-image`, `memchr`); the `rune` re-export facade inherits `opt-level = 2`.



## 2. Profile matrix

All profiles defined in the root `Cargo.toml` (`dev` and `dev-fast` share `[profile.dev.build-override]` at `opt-level = 0`, `debug = false` for workspace build scripts and workspace host build-deps):

| Profile | Key settings | Peak RAM (`rustc`) | Clean build | Use case / scripts |
| --- | --- | --- | --- | --- |
| `dev` | `opt-level=0` workspace, `debug="line-tables-only"`, `opt-level=0` / `debug=false` workspace build scripts, host proc-macros/build-deps, cold tooling/OS-shell/non-streaming target crates (`rune-devtools`, `rune-shell`, `rune-headless`, `rune-wgsl`, `rune-update`) & `wasmi*`, `opt-level=2` / `debug=false` / `codegen-units=32` other external deps (`opt-level=3` on hot crates) | ~2–4 GB | ~1–3 min | `file:line` panic backtraces (use `--config profile.dev.debug=2` for full debugger locals) |
| `dev-fast` | `inherits = "dev"`, `debug=0` (omits workspace `file:line` panic backtraces), `codegen-units=64` workspace (external deps inherit `codegen-units=32`) | ~1.5–3 GB | ~1–2 min (fast relink) | Default local Rust iteration (`scripts/dev-fast.sh`, `scripts/dev-fast.ps1`, and non-`--release` `apps/desktop/scripts/dev.sh` with `SHHH_BUNDLE_I18N=1`) |
| `release-quick` | `inherits = "release"`, `lto=false`, `codegen-units=16` (`opt-level=3`, `incremental=false`) | ~3–5 GB | ~2–5 min | Fast optimized iteration, quick perf checks, Linux release packaging (`.github/workflows/release.yml` + `apps/desktop/scripts/package-linux.sh`) |
| `release-thin` | `inherits = "release"`, `lto="thin"`, `codegen-units=16` (`opt-level=3`, `incremental=false`) | ~4–6 GB | ~4–10 min | Near-release speed for perf checks and daily dogfooding |
| `perf` | `inherits = "release-quick"`, `incremental=false`, `debug=1` | ~3–5 GB | ~2–5 min | Native profiler symbols without fat-LTO cost |
| `release` | `opt-level=3`, `lto="fat"`, `codegen-units=1`, `incremental=false` | ~10 GB | ~25–60 min | Shipped binaries & PGO builds (`apps/desktop/scripts/release.ps1` on Windows x64, `apps/desktop/scripts/build-app.sh` on macOS, `apps/desktop/scripts/dev.sh --release`) |

## 3. Shared build caching, fast linkers, and disk cleanup

Configure `sccache` and linker overrides in your **user** `~/.cargo/config.toml` or environment - do **not** clobber `.cargo/config.toml` (it pins `git-fetch-with-cli`, Windows `+crt-static` + bundled `rust-lld`, Linux `link-order-linux.sh`, WASM `getrandom_backend="wasm_js"` + `+simd128`, and `LIBSQLITE3_FLAGS`).

### Shared `sccache` (Windows / macOS / Linux)

Install once per machine (`cargo install sccache --locked`, `brew install sccache`, or `winget install Mozilla.sccache`), then enable in `~/.cargo/config.toml`:

```toml
[build]
rustc-wrapper = "sccache"
```

Point each machine at one shared cache backend:

| Backend | Required env vars |
| --- | --- |
| **Cloudflare R2 / S3** | `SCCACHE_BUCKET`, `SCCACHE_ENDPOINT`, `SCCACHE_REGION=auto`, `AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY` |
| **LAN WebDAV** | `SCCACHE_WEBDAV_ENDPOINT` (optional `SCCACHE_WEBDAV_USERNAME`, `SCCACHE_WEBDAV_PASSWORD`) |
| **LAN Redis** | `SCCACHE_REDIS=redis://<lan-host>:6379` |

```sh
sccache --show-stats
```

External crates never build incrementally, so `sccache` shares the full dependency graph even during incremental dev builds. With `sccache >= 0.21`, setting `SCCACHE_ALLOW_INCREMENTAL=cache` (as a user env var alongside `SCCACHE_DIR` / `SCCACHE_CACHE_SIZE`) also caches eligible incremental outputs across fresh worktrees without disabling incremental builds globally. If you pass per-invocation `SCCACHE_BASEDIRS=<worktree-root>`, always keep `SCCACHE_BASEDIRS_VERBATIM_ENV_DEPS=CARGO_MANIFEST_DIR,CARGO_MANIFEST_PATH` so live plugin discovery stays bound to the active checkout.

### Fast linkers

Fast linkers are enabled automatically out of the box when installed on `$PATH`; add a target block to **`~/.cargo/config.toml`** only if you want to override the default choice:

| OS | Linker | Install | Configuration |
| --- | --- | --- | --- |
| **Windows** | `rust-lld` | Bundled with Rust (zero install) | Enabled by default in `.cargo/config.toml` |
| **Linux** | `ld.lld`, `ld.mold`, or `wild` | `sudo apt install lld` / `mold` or `cargo install --locked wild-linker` | Auto-detected by `apps/desktop/scripts/link-order-linux.sh` (`ld.lld` → `ld.mold` on Clang/GCC 12+ → `wild` on Clang, falling back to default `cc` if absent or if the auto-selected linker fails). Override in `~/.cargo/config.toml` with `[target.'cfg(target_os = "linux")']` and `rustflags = ["-C", "link-arg=-fuse-ld=..."]` |
| **macOS** | `ld_prime` (default) / `lld` | Built into Xcode 15+ (`brew install lld` optional) | Default is fast; optional `[target.'cfg(target_os = "macos")']`<br>`rustflags = ["-C", "link-arg=-fuse-ld=lld"]` |

For an explicit `wild` override on Linux with Clang, use `rustflags = ["-C", "link-arg=--ld-path=wild"]`. On Windows, **never** set a global `RUSTFLAGS` env var — it overrides `.cargo/config.toml`'s `+crt-static` flags (use `-Sccache` / `SHHH_DEV_SCCACHE=1` with `scripts/dev-fast`, which passes `--remap-path-prefix` via a target-triple `--config` array that concatenates with `[target.'cfg(...)']`).

### Reclaim `target/` disk space

```sh
cargo install cargo-sweep --locked
cargo sweep --time 14          # prune build artifacts untouched for 14+ days
cargo sweep --installed        # prune artifacts from old rustc toolchains
```

## 4. Non-generic (`dyn`) crate boundaries

Keep crate entrypoints that the app calls non-generic (`&dyn Host` / `&mut dyn Host` or concrete data) rather than generic over the host type (`<H: Host>`), leaving thin `H: Host + 'static` wrappers strictly at `rune::El` / `Tx` callback edges:

| Boundary style | Where LLVM compiles feature code | Rebuild cost on `apps/desktop` edit |
| --- | --- | --- |
| Generic (`fn view<H: Host>(h: &mut H)`) | Deferred into `apps/desktop` (re-monomorphized per host) | Re-optimizes feature codegen inside the final crate; breaks parallel leaf caching |
| Dynamic (`fn view(h: &mut dyn Host)`) | Once inside the leaf crate (`.rlib`) | Leaf crate stays cached (`sccache` + Cargo); `apps/desktop` compiles only the thin adapter |

A vtable call at a feature/surface boundary costs ~1 ns against a multi-millisecond frame. Reserve generics for tiny inner loops (`#[inline]` pixel/glyph helpers) where monomorphization actually pays off.
