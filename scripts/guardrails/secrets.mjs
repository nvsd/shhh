// Keeps credentials out of every tracked text file, vendored code included: Google API keys and
// OAuth client secrets and tokens, GitHub, Slack, Anthropic, OpenAI, AWS and Stripe keys, Discord
// bot tokens and webhooks, private key blocks and JWTs. GitHub secret scanning flags any committed
// credential, even one a vendor ships in a public web bundle.
//
// A connector that needs a key reads it at runtime instead: from the page that serves it with an
// environment override (`crates/shhh-ai/src/antigravity_remote.rs`, `SHHH_ANTIGRAVITY_API_KEY`),
// from the environment at build time (`crates/shhh-sync/build.rs`, `SHHH_GOOGLE_CLIENT_SECRET`),
// or from the keychain through `shhh-auth`.
// Runs on Bun or Node >= 18. Usage: node scripts/guardrails/secrets.mjs
import { spawnSync } from "node:child_process";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const root = join(fileURLToPath(new URL("../..", import.meta.url)));

// Each rule's `grep` is a POSIX ERE for `git grep` (it finds candidate lines fast and works with
// any git build); `re` confirms the match in JS with token boundaries. `show` is how many leading
// characters the report may print: never the whole value, so it can't reach CI logs either.
const W = "0-9A-Za-z_-";
const rules = [
  { name: "Google API key", grep: "AIza[0-9A-Za-z_-]{35}", show: 8 },
  { name: "Google OAuth client secret", grep: "GOCSPX-[0-9A-Za-z_-]{28}", show: 9 },
  { name: "Google OAuth refresh token", grep: "1//0[0-9A-Za-z_-]{40,}", show: 6 },
  { name: "Google OAuth access token", grep: "ya29\\.[0-9A-Za-z_-]{30,}", show: 6 },
  { name: "GitHub token", grep: "(ghp|gho|ghu|ghs|ghr)_[0-9A-Za-z]{36}|github_pat_[0-9A-Za-z_]{60,}", show: 6 },
  { name: "Slack token", grep: "xox[abposr]-[0-9A-Za-z-]{20,}", show: 6 },
  { name: "Slack webhook", grep: "hooks\\.slack\\.com/services/T[0-9A-Z]+/B[0-9A-Z]+/[0-9A-Za-z]+", show: 24 },
  { name: "Anthropic API key", grep: "sk-ant-(api|admin|oat|ort)[0-9]{2}-[0-9A-Za-z_-]{40,}", show: 12 },
  { name: "OpenAI API key", grep: "sk-(proj|svcacct|admin)-[0-9A-Za-z_-]{40,}|sk-[0-9A-Za-z]{20}T3BlbkFJ[0-9A-Za-z]{20}", show: 8 },
  { name: "AWS access key", grep: "(AKIA|ASIA)[0-9A-Z]{16}", show: 4, skip: /EXAMPLE$/ },
  { name: "Stripe secret key", grep: "(sk|rk)_live_[0-9A-Za-z]{20,}", show: 8 },
  { name: "Discord bot token", grep: "[MNO][0-9A-Za-z_-]{23,25}\\.[0-9A-Za-z_-]{6}\\.[0-9A-Za-z_-]{27,38}", show: 6 },
  {
    name: "Discord webhook",
    grep: "discord(app)?\\.com/api/webhooks/[0-9]+/[0-9A-Za-z_-]{30,}",
    show: 24,
  },
  // Split so this file doesn't match itself.
  { name: "private key", grep: "-----BEGIN ([A-Z]+ )?PRIVATE " + "KEY-----", show: 0 },
  { name: "JWT", grep: "eyJ[0-9A-Za-z_-]{10,}\\.eyJ[0-9A-Za-z_-]{10,}\\.[0-9A-Za-z_-]{20,}", show: 6 },
];
for (const r of rules) r.re = new RegExp(`(?<![${W}])(?:${r.grep})(?![${W}])`, "g");

// `git grep` searches the work-tree copy of every tracked file (staged new files too), skips
// binaries (`-I`), and exits 1 when nothing matches.
const args = ["grep", "-I", "-n", "-E", "--full-name"];
for (const r of rules) args.push("-e", r.grep);
args.push("--", ":/");
const res = spawnSync("git", args, { cwd: root, encoding: "utf8", maxBuffer: 64 * 1024 * 1024 });
if (res.error || (res.status !== 0 && res.status !== 1)) {
  console.error(`secrets: git grep failed: ${res.error?.message ?? res.stderr.trim()}`);
  process.exit(2);
}

let found = 0;
for (const line of res.stdout.split("\n")) {
  const m = /^([^:]+):(\d+):(.*)$/.exec(line);
  if (!m) continue;
  const [, file, lineNo, text] = m;
  for (const r of rules) {
    for (const hit of text.matchAll(r.re)) {
      if (r.skip?.test(hit[0])) continue;
      const shown = r.show > 0 ? ` ${hit[0].slice(0, r.show)}…` : "";
      console.error(`  ERROR  ${file}:${lineNo}: ${r.name}${shown} is committed`);
      found++;
    }
  }
}

if (found > 0) {
  console.error(
    `secrets: ${found} credential(s) found. Read them at runtime (from the page that serves them, ` +
      "an environment variable, or the keychain through shhh-auth) instead of committing them, " +
      "and rotate any that were real.",
  );
  process.exit(1);
}
console.log("secrets: ok");
