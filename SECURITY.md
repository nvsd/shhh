# Security

## IMPORTANT

We do not accept AI generated security reports. If you submit one, it will be an automatic ban
from the project.

## Threat model

### Overview

Shhh is a personal assistant that runs on your Mac and can see everything on it. Plugins give it
reach: they read and send your messages, drive your browser and desktop, and run coding agents
with shell and file access. See [docs/vision.md](docs/vision.md).

### What Shhh protects

- **Saved logins.** Tokens and cookies live in the macOS keychain, held by the `shhh-auth`
  keeper process, and never in the database, logs or config ([docs/backend.md](docs/backend.md)).
- **Local data.** The local database is encrypted (SQLCipher) and the optional backup vault is
  end-to-end encrypted (`shhh-vault`).
- **Plugin permissions.** Each plugin declares what it needs (files, network, screen,
  accessibility, browser, messages, microphone) in its manifest, and macOS asks before a plugin
  first gets the matching access.

### No sandbox

Plugins are not sandboxed. A plugin you turn on runs with your user's rights, and coding agents
(Antigravity, Codex, Claude Code, OpenCode) run commands and edit files on their own. Permission
prompts keep you aware of what a plugin does; they are not isolation. If you need isolation, run
the agent inside a container or VM.

### Out of scope

| Category | Rationale |
| --- | --- |
| **Sandbox escapes** | Plugins are not sandboxed (see above). |
| **AI provider data handling** | What you send to a cloud model is governed by that provider's policies. |
| **Community plugins and MCP servers** | Plugins and servers you install are outside our trust boundary. |
| **Malicious config or local plugins** | You control your own config and plugin folders; changing them is not a bug. |

---

# Reporting security issues

Please report a security issue through GitHub's private advisory form:
[Report a vulnerability](https://github.com/nvsd/shhh/security/advisories/new). Don't open a
public issue for it.

We'll reply with next steps, keep you informed on the way to a fix, and may ask for more
information.
