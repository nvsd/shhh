// Keeps Google API keys (`AIza` + 35 URL-safe base64 characters) out of every tracked text file,
// vendored code included. A connector that needs a Google web key reads it at runtime (see
// `crates/shhh-ai/src/antigravity_remote.rs`, which reads it from the page with a
// `SHHH_ANTIGRAVITY_API_KEY` override) and never commits it. GitHub secret scanning flags any
// committed key, even one Google ships in a public web bundle.
// Runs on Bun or Node >= 18. Usage: node scripts/guardrails/google-api-key.mjs
import { spawnSync } from "node:child_process";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const root = join(fileURLToPath(new URL("../..", import.meta.url)));
const KEY = "AIza[0-9A-Za-z_-]{35}";
const KEY_RE = new RegExp(`(?<![0-9A-Za-z_-])${KEY}(?![0-9A-Za-z_-])`, "g");

// `git grep` searches the work-tree copy of every tracked file (staged new files too), skips
// binaries (`-I`), and exits 1 when nothing matches.
const res = spawnSync("git", ["grep", "-I", "-n", "-E", "--full-name", KEY, "--", ":/"], {
  cwd: root,
  encoding: "utf8",
  maxBuffer: 64 * 1024 * 1024,
});
if (res.error || (res.status !== 0 && res.status !== 1)) {
  console.error(`google-api-key: git grep failed: ${res.error?.message ?? res.stderr.trim()}`);
  process.exit(2);
}

let found = 0;
for (const line of res.stdout.split("\n")) {
  const m = /^([^:]+):(\d+):(.*)$/.exec(line);
  if (!m) continue;
  const [, file, lineNo, text] = m;
  for (const hit of text.matchAll(KEY_RE)) {
    // Print only the start of the key: the full key must not reach CI logs either.
    console.error(`  ERROR  ${file}:${lineNo}: Google API key ${hit[0].slice(0, 8)}… is committed`);
    found++;
  }
}

if (found > 0) {
  console.error(
    `google-api-key: ${found} Google API key(s) found. Read the key at runtime (from the page that ` +
      "serves it, or an environment variable) instead of committing it.",
  );
  process.exit(1);
}
console.log("google-api-key: ok");
