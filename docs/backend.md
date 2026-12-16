# Shhh backend

Everything below the window: the local database, the sync engine, sign-in, and one connector
per network. The window still shows sample data; it switches to this once the design is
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
| `shhh-ai` | Claude, ChatGPT and Gemini as channels, plus draft reply, summarise and ask-your-inbox. |
| `shhh-app` | The window, `backend.rs` (keychain, data folder, registry of connectors) and `shhh-cli`. |

Ids: an account is `{channel}:{who}` (`email:ada@example.com`, `discord:4242`,
`ai:claude`); threads and messages are `{account}/{network id}`. Several Gmail addresses are
simply several accounts.

## Sign-in, per network

No forms beyond what each network forces.

| Network | How you sign in | What's kept in the keychain |
| --- | --- | --- |
| Gmail | **Sign in with Google** in the browser (OAuth, `https://mail.google.com/`). Repeat to add more addresses. | Refresh + access token |
| Discord | **Scan a QR code** with the Discord phone app (Settings, Scan QR Code). | User token |
| Google Messages / Fi | Google sign-in in a small window, then **tap the matching emoji** on the phone. | libgm session |
| Claude | Paste an API key (Anthropic allows no subscription sign-in for other apps). | Key |
| ChatGPT | Paste an API key for now. "Sign in with ChatGPT" needs a client ID from OpenAI; the flow slots in as an `OpenBrowser` step once there is one. | Key |
| Gemini | Sign in with Google (same client as Gmail) when the build has a Google Cloud project, else an API key. | Token or key |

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
- **Google sign-in** needs a Desktop OAuth client, baked in at build time:

  ```sh
  export SHHH_GOOGLE_CLIENT_ID=…apps.googleusercontent.com
  export SHHH_GOOGLE_CLIENT_SECRET=…        # Desktop clients' secret isn't secret; Google requires it
  export SHHH_GOOGLE_PROJECT=my-project     # optional: lets Gemini use Google sign-in instead of a key
  cargo build --release
  ```

  Setup in Google Cloud Console: create a project, enable the Gmail API (and the Generative
  Language API for Gemini), set up the OAuth consent screen with the `https://mail.google.com/`
  scope, create an OAuth client of type **Desktop app**, and publish the app to **Production**
  (in Testing mode refresh tokens expire after 7 days). Unverified is fine for personal use; Google
  shows a warning screen once.

Other knobs: `SHHH_DATA_DIR` (where the database goes; default is the platform's app-data
folder), `SHHH_DISCORD_BUILD` (pin Discord's client build number instead of reading it from
discord.com), `SHHH_GM_DEBUG=1` (helper logs to stderr).

## shhh-cli

Same database and keychain as the app.

```sh
shhh-cli add gmail            # opens the browser
shhh-cli add discord          # prints a QR code in the terminal
shhh-cli add claude           # asks for the key
shhh-cli add messages         # needs cookies pasted from a browser sign-in (the app does this itself)
shhh-cli accounts
shhh-cli sync                 # stay connected and print what arrives; Ctrl-C to stop
shhh-cli inbox --unread
shhh-cli read 'discord:4242/1234567890'
shhh-cli send 'email:ada@example.com/18c…' 'Sounds good, see you then'
shhh-cli search invoice
shhh-cli ask 'when is the dentist appointment?'
shhh-cli chat claude 'summarise RFC 9110 in three lines'
```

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
