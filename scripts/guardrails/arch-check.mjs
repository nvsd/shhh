// Workspace architecture guardrails for shhh (adapted from anomalyco/opencode Rune guardrails).
// Runs on Bun or Node >= 18 (no Python dependency). Usage: scripts/arch-check.sh
import { execFileSync } from "node:child_process";
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { gitLsFiles, gitPrefix, stripRust } from "./rust-scan.mjs";

const root = join(fileURLToPath(new URL("../..", import.meta.url)));
const gh = process.env.GITHUB_ACTIONS === "true";
const ghPrefix = gh ? gitPrefix(root) : "";

let errors = 0;
function fail(file, msg) {
  errors++;
  console.error(`  ERROR  ${file}: ${msg}`);
  if (gh) console.log(`::error file=${ghPrefix}${file}::${msg}`);
}

// 1. Workspace manifest completeness: every crates/<dir>/Cargo.toml is listed in workspace members.
const rootCargo = readFileSync(join(root, "Cargo.toml"), "utf8");
const cratesDir = join(root, "crates");
if (existsSync(cratesDir)) {
  for (const ent of readdirSync(cratesDir, { withFileTypes: true })) {
    if (!ent.isDirectory()) continue;
    const rel = `crates/${ent.name}`;
    if (!existsSync(join(root, rel, "Cargo.toml"))) continue;
    if (!rootCargo.includes(`"${rel}"`)) {
      fail("Cargo.toml", `crate ${rel} is missing from [workspace].members`);
    }
  }
}

// 2. Single anomalyco/rune rev pin across all Cargo.toml manifests.
const runeRevs = new Map();
for (const manifest of gitLsFiles(root, "Cargo.toml", "crates/*/Cargo.toml")) {
  const full = join(root, manifest);
  if (!existsSync(full)) continue;
  const text = readFileSync(full, "utf8");
  for (const m of text.matchAll(/github\.com\/anomalyco\/rune[^}\n]*rev\s*=\s*"([^"]+)"/g)) {
    const rev = m[1];
    const list = runeRevs.get(rev) ?? [];
    list.push(manifest);
    runeRevs.set(rev, list);
  }
}
if (runeRevs.size > 1) {
  const detail = [...runeRevs.entries()]
    .map(([rev, files]) => `${rev.slice(0, 10)} (${files.join(", ")})`)
    .join("; ");
  fail("Cargo.toml", `multiple anomalyco/rune revisions pinned: ${detail}`);
}

// 3. Crate dependency layering & isolation via `cargo metadata`.
const meta = JSON.parse(
  execFileSync("cargo", ["metadata", "--format-version", "1", "--no-deps"], {
    cwd: root,
    maxBuffer: 16 * 1024 * 1024,
  }).toString("utf8"),
);

const NON_UI_CRATES = new Set([
  "shhh-core",
  "shhh-store",
  "shhh-index",
  "shhh-vault",
  "shhh-sync",
  "shhh-gmail",
  "shhh-discord",
  "shhh-gm",
  "shhh-ai",
]);

const FORBIDDEN_FOR_CORE = new Set([
  "shhh-app",
  "shhh-store",
  "shhh-index",
  "shhh-vault",
  "shhh-sync",
  "shhh-gmail",
  "shhh-discord",
  "shhh-gm",
  "shhh-ai",
  "shhh-web",
  "rune",
]);

for (const pkg of meta.packages) {
  const manifestRel = pkg.manifest_path.startsWith(root + "/")
    ? pkg.manifest_path.slice(root.length + 1)
    : pkg.manifest_path;
  const deps = new Set(pkg.dependencies.filter((d) => d.kind !== "dev").map((d) => d.name));

  if (pkg.name === "shhh-core") {
    for (const bad of FORBIDDEN_FOR_CORE) {
      if (deps.has(bad)) {
        fail(manifestRel, `shhh-core must not depend on ${bad}`);
      }
    }
  }
  if (NON_UI_CRATES.has(pkg.name)) {
    if (deps.has("shhh-app")) {
      fail(manifestRel, `${pkg.name} must not depend on shhh-app`);
    }
    if (deps.has("rune")) {
      fail(manifestRel, `${pkg.name} must not depend on rune (keep UI isolated to shhh-app)`);
    }
  }
}

// 4. Zero `use crate::*;` wildcards in crates/shhh-app/src/ and no persistent `.backdrop_blur()`.
const appFiles = gitLsFiles(root, "crates/shhh-app/src/*.rs");
for (const file of appFiles) {
  const full = join(root, file);
  if (!existsSync(full)) continue;
  const raw = readFileSync(full, "utf8");
  const rawLines = raw.split(/\r?\n/);
  const clean = stripRust(raw, { blankStrings: true });
  const cleanLines = clean.split(/\r?\n/);
  for (let i = 0; i < cleanLines.length; i++) {
    const line = cleanLines[i];
    if (/\buse\s+crate::\*\s*;/.test(line)) {
      fail(`${file}:${i + 1}`, "do not use `use crate::*;` wildcard imports in shhh-app");
    }
    if (/\.backdrop_blur\s*\(/.test(line)) {
      const curRaw = rawLines[i] ?? "";
      const prevRaw = rawLines[i - 1] ?? "";
      if (!curRaw.includes("backdrop-blur: transient") && !prevRaw.includes("backdrop-blur: transient")) {
        fail(
          `${file}:${i + 1}`,
          "avoid persistent `.backdrop_blur()` (pins Metal AGX blit slabs); annotate transient overlays with `// backdrop-blur: transient`",
        );
      }
    }
  }
}

console.log(`arch-check: ${meta.packages.length} crates checked, errors: ${errors}`);
if (errors > 0) process.exit(1);
