#!/usr/bin/env node
// Scaffolds a Shhh plugin: a folder with a `plugin.json` written against the current plugin
// contract (crates/shhh-plugin), and for script plugins an entry module that implements every
// drawer, command and tool the manifest declares. Zero dependencies; runs on Bun or Node >= 18.
//
// Usage:
//   scripts/new-plugin.sh <id> [options]
//
// See `usage()` below, or run with --help.

import { existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const CONTRACT_RS = join(ROOT, "crates", "shhh-plugin", "src", "contract.rs");
const CATALOG_RS = join(ROOT, "crates", "shhh-plugin", "src", "catalog.rs");

const RUNTIMES = ["script", "acp", "mcp"];
const CATEGORIES = ["coding", "communications", "control", "home", "productivity", "shopping", "other"];
const LANGS = ["js", "ts", "tsx"];

function usage() {
  return [
    "Usage:",
    "  scripts/new-plugin.sh <id> [options]",
    "",
    "<id> is the plugin id: lowercase letters, digits and '-', starting with a letter. Prefix",
    "community plugins with your name (ada-weather).",
    "",
    "Options:",
    `  --runtime <kind>     ${RUNTIMES.join(" | ")} (default: script)`,
    `  --category <name>    ${CATEGORIES.join(" | ")} (default: other)`,
    "  --name <text>        Display name (default: from the id)",
    "  --description <text> One line on what it does",
    `  --lang <lang>        Script plugins: ${LANGS.join(" | ")} (default: js)`,
    "  --command <cmd>      ACP/MCP plugins: the program to start (default: a placeholder)",
    "  --arg <arg>          ACP/MCP plugins: an argument to it; repeat for more",
    "  --dir <parent>       Where to create <id>/ (default: ./local-plugins)",
    "  --force              Replace an existing folder, or reuse an official plugin's id",
    "  -h, --help           Show this help",
    "",
    "Examples:",
    "  scripts/new-plugin.sh ada-weather --category productivity",
    "  scripts/new-plugin.sh ada-notes --lang tsx",
    "  scripts/new-plugin.sh ada-agent --runtime acp --category coding --command my-agent --arg acp",
    "  scripts/new-plugin.sh ada-files --runtime mcp --command npx --arg -y --arg @ada/files-mcp",
  ].join("\n");
}

function parseArgs(argv) {
  const opts = {
    id: null,
    runtime: "script",
    category: "other",
    name: null,
    description: null,
    lang: "js",
    command: null,
    args: [],
    dir: resolve(process.cwd(), "local-plugins"),
    force: false,
    help: false,
  };
  const value = (flag, i) => {
    const v = argv[i];
    if (v === undefined || (v.startsWith("-") && flag !== "--arg")) {
      throw new Error(`missing value for ${flag}`);
    }
    return v;
  };
  for (let i = 0; i < argv.length; i++) {
    let arg = argv[i];
    let inline = null;
    const eq = arg.indexOf("=");
    if (arg.startsWith("--") && eq > 0) {
      inline = arg.slice(eq + 1);
      arg = arg.slice(0, eq);
    }
    const take = () => (inline !== null ? inline : value(arg, ++i));
    switch (arg) {
      case "-h":
      case "--help":
        opts.help = true;
        break;
      case "--force":
        opts.force = true;
        break;
      case "--runtime":
        opts.runtime = oneOf("runtime", take(), RUNTIMES);
        break;
      case "--category":
        opts.category = oneOf("category", take(), CATEGORIES);
        break;
      case "--lang":
        opts.lang = oneOf("lang", take(), LANGS);
        break;
      case "--name":
        opts.name = take();
        break;
      case "--description":
        opts.description = take();
        break;
      case "--command":
        opts.command = take();
        break;
      case "--arg":
        opts.args.push(take());
        break;
      case "--dir":
        opts.dir = resolve(take());
        break;
      default:
        if (arg.startsWith("-")) throw new Error(`unknown option: ${arg}`);
        if (opts.id !== null) throw new Error(`unexpected argument: ${arg}`);
        opts.id = arg;
    }
  }
  return opts;
}

function oneOf(what, v, allowed) {
  if (!allowed.includes(v)) {
    throw new Error(`unknown ${what} "${v}" (expected ${allowed.join(", ")})`);
  }
  return v;
}

// Same rule as `shhh_plugin::PluginId::new`.
function checkId(id) {
  if (!id) throw new Error("missing plugin <id>");
  if (id.length > 64 || !/^[a-z][a-z0-9-]*$/.test(id)) {
    throw new Error(
      `bad plugin id "${id}": use lowercase letters, digits and '-', starting with a letter, at most 64 characters`,
    );
  }
}

// `ContractVersion::CURRENT` from crates/shhh-plugin/src/contract.rs, so a manifest is always
// written against the contract this checkout's Shhh speaks.
function contractVersion() {
  const src = readFileSync(CONTRACT_RS, "utf8");
  const m = src.match(/CURRENT:\s*ContractVersion\s*=\s*ContractVersion\s*\{\s*major:\s*(\d+),\s*minor:\s*(\d+)\s*\}/);
  if (!m) throw new Error(`can't find ContractVersion::CURRENT in ${relative(ROOT, CONTRACT_RS)}`);
  return `${m[1]}.${m[2]}`;
}

// Ids of the official plugins in crates/shhh-plugin/src/catalog.rs: each `plugin(` call opens
// with its id string.
function officialIds() {
  if (!existsSync(CATALOG_RS)) return new Set();
  const src = readFileSync(CATALOG_RS, "utf8");
  return new Set([...src.matchAll(/\bplugin\(\s*"([a-z][a-z0-9-]*)"/g)].map((m) => m[1]));
}

function titleCase(id) {
  return id
    .split("-")
    .filter(Boolean)
    .map((w) => w[0].toUpperCase() + w.slice(1))
    .join(" ");
}

function manifest(opts, contract) {
  const name = opts.name ?? titleCase(opts.id);
  const base = {
    contract,
    id: opts.id,
    name,
    version: "0.1.0",
    description: opts.description ?? `TODO: one line on what ${name} does.`,
    category: opts.category,
    publisher: "community",
    stage: "preview",
  };
  const slug = opts.id.split("-").pop();
  switch (opts.runtime) {
    case "script":
      return {
        ...base,
        runtime: { kind: "script", entry: `init.${opts.lang}` },
        contributes: {
          drawers: [{ id: "main", title: name }],
          commands: [{ id: "open", title: `Open ${name}`, slash: slug, opens: "main" }],
          tools: [{ name: "status", description: `What ${name} shows right now.` }],
          voice: [{ phrases: [`open ${name.toLowerCase()}`], run: { command: "open" } }],
        },
      };
    case "acp":
      return {
        ...base,
        runtime: { kind: "acp", command: opts.command ?? "TODO-agent-command", args: opts.args.length ? opts.args : ["acp"] },
        contributes: {
          voice: [{ phrases: [`ask ${name.toLowerCase()} to {task}`], run: "agent" }],
        },
      };
    case "mcp":
      return {
        ...base,
        runtime: { kind: "mcp", command: opts.command ?? "TODO-server-command", args: opts.args },
        contributes: {},
      };
  }
  throw new Error(`unknown runtime ${opts.runtime}`);
}

function entrySource(lang, name, slug) {
  const ts = lang !== "js";
  const view = ts ? "view: unknown" : "view";
  const input = ts ? "_input: unknown" : "_input";
  const count = ts ? "let presses: number = 0;" : "let presses = 0;";
  const body =
    lang === "tsx"
      ? `      return (
        <col pad={16} gap={8}>
          {ui.text(\`${name}: pressed \${presses} times\`)}
          <row key="press" px={10} py={4} radius={6} fill="control-off" onPress={() => { presses += 1; }}>
            Press
          </row>
        </col>
      );`
      : `      return ui.col({ pad: 16, gap: 8 }, [
        ui.text(\`${name}: pressed \${presses} times\`),
        ui.row(
          { key: "press", px: 10, py: 4, radius: 6, fill: "control-off", onPress() { presses += 1; } },
          ["Press"],
        ),
      ]);`;
  return `// ${name}: a Shhh script plugin. Runs in Rune's Psychoscript VM inside Shhh, with no file
// system, network or process access. \`require\` reaches only this folder, @rune/ui and
// @rune/signal.
//
// Every key below matches an id declared under \`contributes\` in plugin.json: rename or add
// one in both places. Shhh reads \`module.exports\`, so keep it (not \`export default\`).
const ui = require("@rune/ui");

${count}

module.exports = {
  drawers: {
    // Draws the drawer. Called again whenever the plugin's state changes.
    main(${view}) {
${body}
    },
  },
  commands: {
    // Runs from /${slug}, the command palette or voice. "opens" in plugin.json opens the drawer.
    open() {},
  },
  tools: {
    // The assistant can call this. Takes and returns plain JSON-like values.
    status(${input}) {
      return { presses };
    },
  },
};
`;
}

function readme(opts, m) {
  const lines = [
    `# ${m.name}`,
    "",
    m.description,
    "",
    `A Shhh ${opts.runtime} plugin, written against plugin contract ${m.contract}.`,
    "",
    "## Files",
    "",
    "- `plugin.json`: the manifest. Its shape is `shhh_plugin::Manifest` (crates/shhh-plugin).",
  ];
  if (opts.runtime === "script") {
    lines.push(
      `- \`init.${opts.lang}\`: the entry module. It implements every drawer, command and tool`,
      "  that `plugin.json` declares under `contributes`.",
      "",
      "Script plugins run in Rune's Psychoscript VM, the same one",
      "`crates/shhh-plugin-script/sample/counter` uses. No build step: TypeScript and JSX compile",
      "on load.",
    );
  } else if (opts.runtime === "acp") {
    lines.push(
      "",
      "Shhh starts `runtime.command` with `runtime.args` and talks to it over the Agent Client",
      "Protocol (https://agentclientprotocol.com) on stdin/stdout. Voice phrases with",
      '`"run": "agent"` hand what was said to the agent as a prompt.',
    );
  } else {
    lines.push(
      "",
      "Shhh starts `runtime.command` with `runtime.args` as a Model Context Protocol server",
      "(https://modelcontextprotocol.io) over stdio. Every tool it lists becomes something the",
      "assistant can do; add voice phrases under `contributes.voice` that run those tools.",
    );
  }
  lines.push(
    "",
    "## Contributions",
    "",
    "Under `contributes` a plugin can declare `drawers`, `commands` (with optional `keys`,",
    "`slash` and `opens`), `tools`, and `voice` intents whose `run` is `{ \"command\": id }`,",
    '`{ "tool": name }`, or `"agent"` (ACP only). Phrases may hold `{slots}` the voice router',
    "fills in.",
    "",
  );
  return lines.join("\n");
}

function main() {
  let opts;
  try {
    opts = parseArgs(process.argv.slice(2));
  } catch (e) {
    console.error(`error: ${e.message}\n\n${usage()}`);
    process.exit(2);
  }
  if (opts.help) {
    console.log(usage());
    return;
  }
  try {
    checkId(opts.id);
    if (opts.runtime === "script" && (opts.command || opts.args.length)) {
      throw new Error("--command and --arg are for acp and mcp plugins");
    }
    if (officialIds().has(opts.id) && !opts.force) {
      throw new Error(`"${opts.id}" is an official plugin's id; pick another (or pass --force)`);
    }
    const dest = join(opts.dir, opts.id);
    if (existsSync(dest)) {
      if (!opts.force) throw new Error(`${dest} already exists (pass --force to replace it)`);
      rmSync(dest, { recursive: true, force: true });
    }
    const m = manifest(opts, contractVersion());
    mkdirSync(dest, { recursive: true });
    writeFileSync(join(dest, "plugin.json"), JSON.stringify(m, null, 2) + "\n");
    const written = ["plugin.json"];
    if (opts.runtime === "script") {
      const entry = `init.${opts.lang}`;
      const slug = opts.id.split("-").pop();
      writeFileSync(join(dest, entry), entrySource(opts.lang, m.name, slug));
      written.push(entry);
    }
    writeFileSync(join(dest, "README.md"), readme(opts, m));
    written.push("README.md");

    const shown = relative(process.cwd(), dest) || ".";
    console.log(`Created ${opts.runtime} plugin "${opts.id}" (contract ${m.contract}) in ${shown}/`);
    for (const f of written) console.log(`  ${f}`);
    if (opts.runtime !== "script" && !opts.command) {
      console.log(`Next: set runtime.command in ${shown}/plugin.json to the program Shhh should start.`);
    }
    if (!opts.description) {
      console.log(`Next: write the description in ${shown}/plugin.json.`);
    }
  } catch (e) {
    console.error(`error: ${e.message}`);
    process.exit(1);
  }
}

main();
