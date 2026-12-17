# Shhh backend

Everything below the window: the local database, the sync engine, sign-in, and one connector
per network. The window runs on it through `crates/shhh-app/src/live.rs`; it switched once the design was
approved. Until then `shhh-cli` drives the backend from a terminal.

## Crates

| Crate | What it holds |
| --- | --- |
| `shhh-core` | The model (`Account`, `Thread`, `Message`, ids), the async `Connector` and `Login` traits, the `Event`s connectors emit, `SecretStore`. Plus the sample data the window uses today. |
| `shhh-store` | SQLite with SQLCipher encryption, FTS5 search, numbered migrations, the outbox, drafts, attachment blobs by sha256. |
| `shhh-sync` | The engine: one writer thread batching events into the store, a supervisor per account (backoff 1s to 5 min), the outbox, sign-in flows, and OAuth (loopback + PKCE). |
| `shhh-gmail` | Gmail, any number of accounts. |
| `shhh-discord` | Discord DMs and group DMs. |
| `shhh-gm` | Google Messages and Google Fi texts, through the `shhh-gm` Go helper in `bridge/gm`. |
| `shhh-ai` | Claude, ChatGPT and Gemini as channels, plus draft reply, summarise and ask-your-inbox. `agents.rs`: Claude Code and Codex sessions on this computer as AI threads (herdr-style status, replies through `claude -p --resume` / `codex exec resume`), added automatically when `~/.claude/projects` or `~/.codex/sessions` exists. |
| `shhh-app` | The window, `backend.rs` (keychain, data folder, registry of connectors) and `shhh-cli`. |
| `shhh-auth` | The sign-in keeper: a long-lived process that owns the keychain and reads sessions from your own browsers (Chromium family, Firefox, Safari). JSON lines over a Unix socket. macOS. |
| `shhh-web` | The sign-in window: a small web view (wry) that a sign-in opens when a network only lets people in through its own web page (Google Messages). JSON lines on stdin/stdout; driven by `shhh-app/src/web_window.rs`. macOS and Windows only. |

Ids: an account is `{channel}:{who}` (`email:ada@example.com`, `discord:4242`,
`ai:claude`); threads and messages are `{account}/{network id}`. Several Gmail addresses are
simply several accounts.

## Sign-in, per network

No forms beyond what each network forces.

| Network | How you sign in | What's kept in the keychain |
| --- | --- | --- |
| Gmail | **Sign in with Google** in the browser (OAuth, `https://mail.google.com/`). Repeat to add more addresses. | Refresh + access token |
| Discord | Sign in at discord.com in the sign-in window; Shhh reads the token it stores there. (`SHHH_DISCORD_QR=1` uses the old phone-QR flow, which Discord often blocks with a CAPTCHA.) | User token |
| Google Messages / Fi | Your Google session from your own browser (opens messages.google.com there if you're not signed in), then **tap the matching emoji** on the phone. | libgm session |
| Gemini (your chats) | Your Google session from your own browser. | Google cookies |
| ChatGPT (your chats) | Your chatgpt.com session from your own browser; read in a hidden web view. | Session cookie |
| Claude Projects | Claude Code's own sign-in on this computer (never refreshed by Shhh, which would sign Claude Code out). | Org id only |
| Claude | Paste an API key (Anthropic allows no subscription sign-in for other apps). | Key |
| ChatGPT | Paste an API key for now. "Sign in with ChatGPT" needs a client ID from OpenAI; the flow slots in as an `OpenBrowser` step once there is one. | Key |
| Gemini | Sign in with Google (same client as Gmail) when the build has a Google Cloud project, else an API key. | Token or key |

**Browser sessions.** A sign-in that only needs a website's cookies takes them from the browser
you already use: the default browser first, then any other (Chrome, Arc, Dia, Brave, Edge,
Vivaldi, Comet, Chromium, Firefox, Zen; Safari only with Full Disk Access). If you aren't signed
in, the page opens in your default browser and Shhh waits (up to 10 minutes) until the cookies
appear. Chromium browsers encrypt cookies with a keychain key, so the first time macOS asks to
let `shhh-auth` use "Chrome Safe Storage" (choose Always Allow). Where browsers can't be read
(Windows), the built-in `shhh-web` window is the fallback.

**`shhh-auth`, the sign-in keeper.** On macOS saved logins go through a small separate process,
`shhh-auth` (crate `shhh-auth`), that the app starts on first use and leaves running. It owns the
keychain items and reads browser cookies, over a Unix socket in the data folder (`auth.sock`,
same user only). Because it's rebuilt rarely, rebuilding, updating or crashing the app never
signs anyone out or brings up keychain prompts; an app rebuild keeps talking to the keeper that
is already running. The first time the keeper reads items the app wrote before, macOS asks once
per item. `SHHH_NO_AUTH_KEEPER=1` keeps secrets in-process; `SHHH_AUTH_BIN` points at a keeper
built elsewhere.

Secrets never touch the database, logs or config: connectors hand refreshed tokens to the
engine, which writes them straight to the keychain (`app.shhh` service, account id as the
keychain account). The database key lives there too. On a machine with no keychain (a Linux box
without a Secret Service, CI) secrets are kept in memory for the run and the database is left
unencrypted as `shhh-plain.db`, since its key couldn't be kept.

## Building

```sh
cargo build --workspace          # also builds the Go helper next to the binaries
cargo test --workspace
```

- **Go** (1.26, or any Go that can download its toolchain) builds `shhh-gm`. Without Go the build
  still works and Google Messages says the helper is missing. `SHHH_SKIP_GO=1` skips it on purpose;
  `SHHH_GM_BIN` points at a helper built elsewhere.
- `scripts/bundle-mac.sh` always rebuilds, then copies `shhh`, `shhh-cli`, `shhh-gm` and
  `shhh-web` into `Shhh.app`. Google Messages needs both helpers in the bundle. On a Mac without
  Go it downloads `shhh-gm` from the latest GitHub release instead (`shhh-gm-macos-arm64`, checked
  against `SHA256SUMS.txt`, or taken out of `Shhh-macos-arm64.tar.gz` on older releases);
  `SHHH_NO_FETCH=1` turns that off.
- **Google sign-in** uses each person's own Desktop OAuth client. Release builds carry none.
  The first time someone adds Gmail (or Gemini with Google sign-in), Shhh opens Google Cloud's
  "create client" page and asks for one field: paste the downloaded `client_secret_….json`
  (or the client ID, a space, and the secret). It goes in the keychain under
  `google-oauth-client` and is used from then on.

  For your own dev builds, `.env.google` at the repo root (git ignored) still bakes a client in,
  and exported variables of the same names win over both:

  ```sh
  SHHH_GOOGLE_CLIENT_ID=…apps.googleusercontent.com
  SHHH_GOOGLE_CLIENT_SECRET=…        # Desktop clients' secret isn't secret; Google requires it
  SHHH_GOOGLE_PROJECT=my-project     # optional: lets Gemini use Google sign-in instead of a key
  ```

  Order: environment, then the pasted client, then `.env.google`. CI never writes `.env.google`.
  `shhh-cli doctor` says whether a client is set.

  Setup in Google Cloud Console: create a project, enable the Gmail API (and the Generative
  Language API for Gemini), set up the OAuth consent screen with the `https://mail.google.com/`
  scope, create an OAuth client of type **Desktop app**, and publish the app to **Production**
  (in Testing mode refresh tokens expire after 7 days). Unverified is fine for personal use; Google
  shows a warning screen once.

Other knobs: `SHHH_DATA_DIR` (where the database goes; default is the platform's app-data
folder), `SHHH_DISCORD_BUILD` (pin Discord's client build number instead of reading it from
discord.com), `SHHH_GM_DEBUG=1` (helper logs to stderr).

## Driving it without the window

Three ways in, all running the same code (`crates/shhh-app/src/ops.rs`) against the same
database and keychain as the app.

### shhh-cli

```sh
shhh-cli status                # accounts, connection state, counts, the outbox
shhh-cli doctor                # keychain, Google client, Go helper, which services are reachable
shhh-cli logs 100              # the log file's tail (never message text or secrets)
shhh-cli add sandbox           # offline test network, see below
shhh-cli add gmail             # opens the browser
shhh-cli add discord           # prints a QR code in the terminal
shhh-cli add claude            # asks for the key
shhh-cli add messages          # needs cookies pasted from a browser sign-in (the app does this itself)
shhh-cli sync                  # stay connected and print what arrives; Ctrl-C to stop
shhh-cli inbox --unread --channel discord
shhh-cli read 'discord:4242/1234567890' --mark-read
shhh-cli send 'email:ada@example.com/18c…' 'Sounds good, see you then'
shhh-cli retry <local-id> | older <thread> | pin <thread> | mark-read <thread>
shhh-cli search invoice
shhh-cli ask 'when is the dentist appointment?'
shhh-cli draft <thread> 'say yes but ask to move it to 3pm'
shhh-cli chat claude 'summarise RFC 9110 in three lines'
```

`--json` on any command prints the raw result instead of text, for scripts. `SHHH_DATA_DIR`
points it at another database (the default is the app's).

### MCP server

`shhh-cli mcp` serves the same operations as MCP tools over stdio: `status`, `doctor`, `logs`,
`inbox`, `read_thread`, `send_message`, `retry_send`, `search`, `load_older`, `mark_read`,
`pin_thread`, `wait_for_events`, `sign_in_start`/`sign_in_next`, `remove_account`, `ai_ask`,
`ai_draft`, `ai_summarise`, `ai_chat`, `sandbox_say`. The engine keeps running between calls, so
accounts stay connected and an agent can send something, then `wait_for_events` to see what
came back.

While the Shhh app is open it serves the same tools on `mcp.sock` in its data folder, and
`shhh-cli mcp` just relays stdio to it, so an agent drives the app's own engine (no second set of
connections, no double sends, changes show in the window). With the app closed, `shhh-cli mcp`
starts its own engine on the same data. `shhh-cli mcp --sandbox` uses `./.shhh-dev` instead.

The repo's `.mcp.json` registers two servers through `scripts/shhh-mcp.sh`, which runs an
already-built `shhh-cli` (so Claude Code doesn't time out waiting for cargo): `shhh` (real data,
the open app) and `shhh-sandbox` (`.shhh-dev/`). Build once with
`cargo build --release -p shhh-app --bin shhh-cli`; `SHHH_CLI` picks a specific binary.

### The sandbox network

`add sandbox` (or `sign_in_start` with `network: sandbox`) adds a pretend network that needs no
internet or account: ten sample threads labelled as Messages, Fi, Discord, email and AI; every
message you send gets a typing indicator and a reply; `older` loads three pages of history.
Words in a message steer it: `#fail` fails the send temporarily (the outbox retries, then gives
up), `#fatal` fails it for good, `#quiet` gets no reply. `shhh-cli sandbox say <thread> <text>`
makes the other person write to you. `SHHH_SANDBOX_CHATTER=<seconds>` makes someone write every
so often. `cargo test -p shhh-app --test sandbox` runs the whole backend this way.

### Logs

Always written to `<data dir>/logs/shhh.log` (5 MB, one old file kept). `SHHH_LOG=debug` (or
`SHHH_LOG=shhh_discord=debug,info`) raises the level and also prints to stderr. Logs record
account states, reconnects, send failures and tool calls, never message text or secrets.

## How each connector works

**Gmail.** The Gmail API for everything: a first sync of the last 90 days (up to 500 threads),
then `history.list` from the saved history id; a stale id falls back to a full resync. An IMAP
IDLE connection on INBOX (XOAUTH2) only says "something changed" so new mail lands within
seconds, with a 60-second poll as backup. Replies go through `messages.send` in the same thread
with proper `In-Reply-To`/`References`; reading a thread clears `UNREAD` in Gmail. HTML is
sanitised and quoted text trimmed for the bubble view.

**Discord.** A user-session client that looks like the web client: the same identify
properties and client build number, zlib-stream compression, heartbeats with jitter, resume
after drops. It follows DMs and group DMs only. After each reconnect it fetches a few recent
messages for the DMs that changed (at most 15 channels, spaced out); older history loads only
when you scroll up. Sends carry the outbox id as the nonce so the echo matches, and are never
retried automatically. This is against Discord's terms for automated user accounts; keeping to
human-paced, human-triggered actions keeps the risk low but not zero.

**Google Messages / Fi.** `bridge/gm` is a small Go program that embeds libgm (from
mautrix-gmessages) and speaks JSON lines over stdin/stdout. It keeps nothing on disk; the
session comes from the keychain at start and every rotation goes back there. Conversations on a
Google Fi line are labelled Fi. The phone has to stay online, as with messages.google.com.
Google-account pairing can drop after an hour or two on some accounts (a known libgm issue
being worked on); the account then shows "needs sign-in".

**AI.** Each provider is an account and each chat a thread. Sending a message sends the
conversation so far to the provider's API (Claude Messages API with Opus 5.5, OpenAI Responses
API, Gemini API) and the reply comes back as a message in amber. New chats are titled from the
first message. The layer adds draft reply, summarise thread and ask-your-inbox (local keyword
search, then the model answers citing the messages it used), using a quick model for drafts.

## Licensing

`bridge/gm` links libgm, which is AGPL-3.0, so the `shhh-gm` helper binary is AGPL-3.0 (its
source is here, which covers distributing it). The Rust crates stay MIT; they only talk to the
helper over a pipe.

## Differences from the architecture doc

- Gmail uses the Gmail API with IMAP IDLE as a wake-up, not IMAP fetch plus SMTP. The Rust IMAP
  crate doesn't expose Gmail's thread ids, and the API gives threads, labels and sends with the
  same OAuth token.
- ChatGPT is API key only until OpenAI issues a client ID for "Sign in with ChatGPT".
- Discord server channels aren't followed yet (DMs and group DMs only).
