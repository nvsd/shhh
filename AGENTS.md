# AGENTS.md

Working rules for anyone (human or agent) building Shhh.

## How we work

- **Implement, drive the app, iterate.** Using the app is the test. Build the feature, run it, use it, fix what you see. Don't spend time on extra checks, test suites or verification passes.
- **One thread per bug or feature, all in parallel.** Every bug, feature or idea gets its own piece of work. Don't batch.
- **Commit straight to `main`.** No PRs, no feature branches. `git pull --rebase` before every push.

## Product rules

- **Never describe Shhh as quiet or calm.** The name is ironic. Not in copy, docs or design.
- **Never use sparkle icons.** Show the real source logo (Claude, OpenAI, Gemini, Gmail, Discord, Messages) instead.
- **Follow the Seven Years design system** for everything: components, type, colour, spacing. Its tokens are converted to Rune in `crates/shhh-app/src/ui/theme.rs`.
