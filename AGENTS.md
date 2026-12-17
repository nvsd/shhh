# AGENTS.md

Working rules for anyone (human or agent) building Shhh.

**Goal: maximum productivity and iteration speed. Get from request to the running app as fast as possible.**

## How we work

- **Implement, drive the app, iterate.** Using the app is the test. Build the feature, run it, use it, fix what you see. No lint, no tests, no verification passes. Just build it at the end.
- **One thread per bug or feature, all in parallel.** Every bug, feature or idea gets its own piece of work. Don't batch.
- **Commit straight to `main`.** No PRs, no feature branches. `git pull --rebase` before every push.

## Product rules

- **Never describe Shhh as quiet or calm.** The name is ironic. Not in copy, docs or design.
- **Never use sparkle icons.** Show the real source logo (Claude, OpenAI, Gemini, Gmail, Discord, Messages) instead.
- **Follow the Seven Years design system** for everything: components, type, colour, spacing. Its tokens are converted to Rune in `crates/shhh-app/src/ui/theme.rs`.
